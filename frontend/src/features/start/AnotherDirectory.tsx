/** Another directory of one of the person's computers, as a row of the "Where it runs" list and the control that row opens.
 *
 * The list offers, after its environments, one row per connected machine the person may register on ("Another directory on
 * <machine>…"). Choosing it opens, in place, the roots of that machine and the short rest of the path typed (the same
 * directory control the thread's directory uses), checked on the machine before anything is registered; the directories
 * used last on that machine come first. Registering makes the environment and hands it to the dialog that asked, which
 * selects it. One control for the start dialog, the thread's switch and the fork dialog.
 */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { FolderPlus } from 'lucide-react';
import { useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useStore } from 'zustand';

import { ApiError, client } from '@/api/client';
import { environmentsQuery, registerEnvironment } from '@/api/environments';
import { READ_NOW } from '@/api/freshness';
import { machinesQuery } from '@/api/resources';
import { DirectoryControl, directoryProblem, type DirectoryControlHandle } from '@/features/directory/DirectoryControl';
import { directoryReader } from '@/features/directory/listing';
import type { Environment, Machine } from '@/generated/api-types';
import { useActKey } from '@/lib/forms';
import { holds } from '@/lib/permissions';
import { Button } from '@/ui/Button';
import { ErrorAlert } from '@/ui/ErrorState';
import { Input } from '@/ui/Input';

/** A connected machine the person may register an environment on: online, and the use of it theirs (a shared host's own page holds the permissions). */
export function mayRegisterOn(machine: Machine): boolean {
  const page = machine.host ? 'host' : 'machine';
  return machine.online && machine.status === 'active' && [`${page}.view`, `${page}.use`].every((permission) =>
    holds(machine.access, permission) && !machine.access?.admin_only?.includes(permission));
}

/** The machines that get a row. Those a parent already read may be given; otherwise they are read once the list is warm (the pointer or the keyboard reached it), never at a page's opening. */
export function useRegistrableMachines(given?: readonly Machine[], warmAtOnce = false): { machines: Machine[]; warm: () => void } {
  const [warm, setWarm] = useState(warmAtOnce);
  const read = useQuery({ ...machinesQuery, enabled: given === undefined && warm });
  return { machines: (given ?? read.data ?? []).filter(mayRegisterOn).sort(computersFirst), warm: () => setWarm(true) };
}
/** A person's computers before the hosts: another directory is a directory of a computer somebody works on, and a host
 * (the one an installation brings among them) mostly offers none. The order within each stays the list's own. */
function computersFirst(left: Machine, right: Machine): number {
  const host = (machine: Machine) => machine.host === null || machine.host === undefined ? 0 : 1;
  return host(left) - host(right);
}

/** The rows' props for `PlacePicker`. */
export interface DirectoryRows { machines: readonly Machine[]; onPick: (machineId: string) => void }

/** The control a row opened: roots of the machine, the short rest typed, its check, and the name the environment takes. */
export function AnotherDirectory({ machine, homeId, onRegistered, onCancel }: { machine: Machine; homeId: string; onRegistered: (environmentId: string) => void; onCancel: () => void }) {
  const reader = useStore(client.session, () => directoryReader());
  return <Registration key={`${reader}:${machine.id}`} machine={machine} homeId={homeId} reader={reader} onRegistered={onRegistered} onCancel={onCancel} />;
}

function Registration({ machine, homeId, reader, onRegistered, onCancel }: { machine: Machine; homeId: string; reader: string; onRegistered: (environmentId: string) => void; onCancel: () => void }) {
  const { t } = useTranslation();
  const actKey = useActKey();
  const [root, setRoot] = useState('');
  const [name, setName] = useState('');
  const [ready, setReady] = useState(false);
  const directory = useRef<DirectoryControlHandle | null>(null);
  const sent = useRef(new Set<string>());
  const queryClient = useQueryClient();
  const register = useMutation({
    mutationFn: async (body: { machine: string; root: string; name: string }) => {
      const key = actKey({ ...body, homeId });
      if (directoryReader() !== reader || directory.current === null) throw new DOMException('Directory reader changed', 'AbortError');
      // A lost write reply must reach the original idempotent receipt even if its path changed later.
      const verified = sent.current.has(key) ? Promise.resolve() : directory.current.verify();
      // Awaited below; a refusal that comes while the list is read is told there and not as an unhandled one.
      verified.catch(() => undefined);
      if (body.name.trim() === '') {
        // Nothing was typed for its name, so a new environment would take its path as its name. Where this very
        // directory of this machine is an environment already (it is chosen again), that one is what the person means:
        // it is taken at once, and nothing is checked or registered (which answered that the name is taken).
        const mine: readonly Environment[] = await queryClient.query({ ...environmentsQuery(homeId), ...READ_NOW }).catch(() => []);
        const registered = mine.find((environment) => environment.machine?.id === body.machine && environment.workspace_root === body.root);
        if (registered !== undefined) return registered;
      }
      await verified;
      if (directoryReader() !== reader) throw new DOMException('Directory reader changed', 'AbortError');
      sent.current.add(key);
      return registerEnvironment(body.machine, { name: body.name.trim() === '' ? body.root : body.name.trim(), root: body.root, home_id: homeId }, key);
    },
    onSuccess: (environment) => {
      if (directoryReader() !== reader) return;
      onRegistered('environment_id' in environment ? String(environment.environment_id) : environment.id);
      setRoot(''); setName('');
    },
  });
  const fieldFailure = register.error instanceof ApiError && register.error.faults().some((fault) => fault.path === 'root' || fault.path === 'path');
  return <form className="flex flex-col gap-3" data-another-directory onSubmit={(event) => { event.preventDefault(); if (ready && root !== '') register.mutate({ machine: machine.id, root, name }); }}>
    <DirectoryControl key={machine.id} ref={directory} target={{ kind: 'machine', machine }} value={root}
      onChange={(value) => { setRoot(value); if (register.error !== null) register.reset(); }} onReady={setReady} disabled={register.isPending}
      error={fieldFailure ? directoryProblem(register.error) : undefined} />
    <Input label={t('start.where.envName')} optional value={name} disabled={register.isPending} onChange={(event) => { setName(event.target.value); if (register.error !== null) register.reset(); }} autoComplete="off" />
    {register.error !== null && !fieldFailure && <ErrorAlert error={register.error} />}
    <div className="flex items-center gap-2">
      <Button type="submit" size="sm" icon={<FolderPlus aria-hidden />} pending={register.isPending} disabled={!ready || root === ''}>{t('start.where.use')}</Button>
      <Button size="sm" variant="ghost" disabled={register.isPending} onClick={onCancel}>{t('common.cancel')}</Button>
    </div>
  </form>;
}

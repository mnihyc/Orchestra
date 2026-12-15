import { machineCapacityWords } from '@/features/resources/machines/MachineCapacityLine';
import { factLine } from '@/ui/Choice';
import { Select } from '@/ui/Select';
import { ResourcePicker } from '@/ui/ResourcePicker';
import { AnotherDirectory, useRegistrableMachines } from '@/features/start/AnotherDirectory';
import { PlacePicker, type PlaceRow } from '@/features/start/PlacePicker';
import { environmentPlaceWhy } from '@/features/start/words';
/** Where the result works: the same environment, another one the person manages or a new one at a place, with the files that go along into it.
 *
 * Where the result works, as the dialog that starts a thread asks it, in the three ways a thread can be placed: the
 * environment it is in now (its files are shared and nothing is copied), another environment the person manages
 * (the files are copied into it), or a new one at a place of their choosing, with all, some or none of the files.
 * The places list is the hosts the person may use, with how full each is and what it has, and then the existing
 * environments they manage. A host that is full can still be chosen, unless it takes nothing more, and says so.
 */
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { useEffect, useState } from 'react';
import { useStore } from 'zustand';
import { client } from '@/api/client';
import type { TFunction } from 'i18next';
import { useTranslation } from 'react-i18next';
import { useFormatContext } from '@/lib/appearance';

import { placesQuery } from '@/api/forks';
import type { Choices, WhereChoice } from '@/features/change/choices';
import { FilesChoice } from '@/features/change/Files';
import { ChangeDirectory } from '@/features/change/Directory';
import { WorkspaceInstructions } from '@/features/start/WorkspaceInstructions';
import { useFocusFirst } from '@/features/change/Sentence';
import type { MoveMachine, Place, PlaceEnvironment, PlaceHost, Thread } from '@/generated/api-types';
import { HostCapacityLine } from '@/features/start/PlaceCapacity';
import { hostNotes } from '@/features/resources/hosts/words';
import { TemporaryChoice } from '@/features/resources/environments/Temporary';
import { resourceChoice, resourcePreview } from '@/features/resource-facts/ResourceFacts';
import { Checkbox } from '@/ui/Checkbox';
import { ErrorAlert } from '@/ui/ErrorState';
import { InlineAlert } from '@/ui/InlineAlert';
import { Input } from '@/ui/Input';

const isEnvironment = (place: Place): place is PlaceEnvironment => 'environment' in place;
const isHost = (place: Place): place is PlaceHost => 'automatic' in place;

/** The destination's short name stays in the page; capacity and refusals are read inside its dropdown. */
export function HostChoices({ hosts, value, onChange, loading, machines = [], machine = null, onMachine }: { hosts: readonly PlaceHost[]; value: string | null; onChange: (hostId: string | null) => void; loading: boolean; machines?: readonly MoveMachine[]; machine?: string | null; onMachine?: (id: string | null) => void }) {
  const { t } = useTranslation();
  const format = useFormatContext();
  if (loading) return <p className="text-sm text-text-muted">{t('changeCompact.loadingPlaces')}</p>;
  const automatic = hosts.find((place) => place.automatic);
  return (
    <ResourcePicker pickerKey="change.Where.change.where.place"
      label={t('change.where.place')}
      value={machine === null ? value ?? 'automatic' : `machine:${machine}`}
      fieldClassName="w-fit max-w-full"
      onValueChange={(next) => {
        if (next.startsWith('machine:')) { onMachine?.(next.slice('machine:'.length)); return; }
        onMachine?.(null);
        onChange(next === 'automatic' ? null : next);
      }}
      options={[
        {
          value: 'automatic',
          name: automatic === undefined ? t('changeCompact.automatic') : t('changeCompact.automaticHost', { host: automatic.host.name }),
          ...(automatic === undefined ? { description: t('change.where.noHost') } : { ...resourceChoice({ kind: 'host', host: automatic.host, place: automatic }),
            description: <HostCapacityLine host={automatic} /> }),
          disabled: !hosts.some((place) => place.usable),
        },
        ...hosts.map((place) => {
          const notes = hostNotes(place, t);
          return {
            value: place.host.id,
            name: place.host.name,
            resource:{kind:'host',id:place.host.id,data:place},
            preview: resourcePreview({ kind: 'host', host: place.host, place }),
            description: <HostCapacityLine host={place} reason={notes.off ?? notes.warn ?? (place.usable ? null : t('uniformMoves.unavailable'))} />,
            disabled: !place.usable || notes.off !== null,
          };
        }),
        ...machines.map((place) => ({ value: `machine:${place.machine.id}`, name: place.machine.name, resource:{kind:'machine',id:place.machine.id,data:place},
          description: factLine([!place.usable && (place.reasons.length === 0 ? t('uniformMoves.unavailable') : place.reasons.join(' ')), t('uniformMoves.directory'), machineCapacityWords(place.capacity, t, format)], t('resourceFacts.separator')),
          disabled: !place.usable })),
      ]}
    />
  );
}

export interface WhereProps {
  destinationTopic?: string | undefined;
  carryWorkspace?: boolean;
  thread: Thread;
  choices: Choices;
  onChange: (patch: Partial<Choices>) => void;
  /** Whether the result is a new thread: a fork of a thread that stays where it is shares nothing with it. */
  fork: boolean;
  focus?: boolean;
  /** Whether the control for another directory of a machine stands open: its directory is not chosen until it is used. */
  onChoosingDirectoryChange?: (choosing: boolean) => void;
}

export function Where({ thread, choices, onChange, fork, destinationTopic, carryWorkspace = false, focus = false, onChoosingDirectoryChange }: WhereProps) {
  const { t } = useTranslation();
  const places = useQuery(placesQuery(destinationTopic ?? thread.topic_id));
  const me = useStore(client.session, (state) => state.userId);
  const queryClient = useQueryClient();
  const registrable = useRegistrableMachines(undefined, true);
  const [directoryOn, setDirectoryOn] = useState<string | null>(null);
  const directoryMachine = registrable.machines.find((machine) => machine.id === directoryOn) ?? null;
  const choosingDirectory = directoryMachine !== null;
  useEffect(() => {
    onChoosingDirectoryChange?.(choosingDirectory);
    return () => { if (choosingDirectory) onChoosingDirectoryChange?.(false); };
  }, [choosingDirectory, onChoosingDirectoryChange]);
  const where = choices.where;
  const set = (next: WhereChoice) => onChange({ where: next });
  const current = thread.environment;
  const hasSourceFiles = current !== null;
  const ref = useFocusFirst<HTMLDivElement>(focus);

  const list = places.data ?? [];
  const hosts = list.filter(isHost);
  const environments = list.filter(isEnvironment).filter((place) => place.environment.id !== current?.id);

  const kind = where.kind;
  return (
    <div ref={ref} className="flex flex-col gap-3" data-change-where>
      {where.kind === 'new' && <Input label={t('change.where.name')} optional hint={t('change.where.nameHint')} value={where.name} onChange={(event) => set({ ...where, name: event.target.value })} autoComplete="off" />}
      <Select
        label={t('change.where.label')}
        fieldClassName="w-fit max-w-full"
        value={kind}
        onValueChange={(next) => {
          if (next === 'same') set({ kind: 'same' });
          else if (next === 'use') set({ kind: 'use', id: environments.find((place) => place.usable)?.environment.id ?? '', files: { mode: hasSourceFiles ? 'all' : 'none' } });
          else set({ kind: 'new', hostId: null, name: '', files: { mode: hasSourceFiles ? 'all' : 'none' }, home: false, privateViews: hasSourceFiles, onlyMe: false });
        }}
        options={[
          ...(current === null ? [] : [{ value: 'same', name: t(fork ? 'changeCompact.sharedEnvironment' : 'changeCompact.currentEnvironment', { name: current.name }), ...resourceChoice({ kind: 'environment', environment: current }) }]),
          { value: 'use', name: t(hasSourceFiles ? 'changeCompact.destination.use' : 'start.where.useExisting') },
          { value: 'new', name: t(hasSourceFiles ? 'changeCompact.destination.new' : 'start.where.createNew') },
        ]}
      />

      {places.isError && <ErrorAlert error={places.error} />}

      {where.kind === 'use' && (
        <div className="flex flex-col gap-3">
          {places.isPending ? (
            <p className="text-sm text-text-muted">{t('changeCompact.loadingPlaces')}</p>
          ) : environments.length === 0 && registrable.machines.length === 0 ? (
            <InlineAlert tone="info">{t(hasSourceFiles ? 'change.where.noOther' : 'start.where.noExisting')}</InlineAlert>
          ) : (
            <PlacePicker
              label={t('change.where.another')}
              hideLabel={false}
              placeholder={t('changeCompact.chooseEnvironment')}
              fieldClassName="w-fit max-w-full"
              value={where.id === '' ? null : where.id}
              onPick={(id) => { setDirectoryOn(null); set({ ...where, id }); }}
              directories={{ machines: registrable.machines, onPick: setDirectoryOn }}
              rows={environments.map((place): PlaceRow => ({
                id: place.environment.id,
                name: place.environment.name,
                room: place.room, running: place.environment.activity?.running_threads,
                capacity: place.capacity,
                on: place.environment.placement === 'connected' ? place.machine?.name ?? place.host?.name ?? null : place.host?.name ?? place.machine?.name ?? null,
                owner: place.environment.owner.id === me ? null : place.environment.owner,
                state: place.usable && place.environment.status !== 'running' ? t(`environments.status.${place.environment.status}`) : null,
                group: place.usable ? 'ready' : 'unavailable',
                reason: place.usable ? null : environmentPlaceWhy(place, t),
                status: place.environment.status,
                keywords: [place.environment.address, place.environment.owner.display_name],
              }))}
            />
          )}
          {directoryMachine !== null && <AnotherDirectory machine={directoryMachine} homeId={thread.org_id} onCancel={() => setDirectoryOn(null)}
            onRegistered={(id) => { setDirectoryOn(null); void queryClient.invalidateQueries({ queryKey: ['places'] }); set({ ...where, id }); }} />}
          {!carryWorkspace && hasSourceFiles && <FilesChoice value={where.files} onChange={(files) => set({ ...where, files })} />}
        </div>
      )}

      {where.kind === 'new' && (
        <div className="flex flex-col gap-3">
          <HostChoices hosts={hosts} value={where.hostId} onChange={(hostId) => set({ ...where, hostId })} loading={places.isPending} />
          {!carryWorkspace && hasSourceFiles && <FilesChoice value={where.files} onChange={(files) => set({ ...where, files })} />}
          {hasSourceFiles && <Checkbox label={t('fork.files.home')} checked={where.home} onCheckedChange={(home) => set({ ...where, home })} />}
          {hasSourceFiles && <Checkbox label={t('fork.files.privateViews')} checked={where.privateViews} onCheckedChange={(privateViews) => set({ ...where, privateViews })} />}
          <Checkbox label={t('change.where.onlyMe')} checked={where.onlyMe} onCheckedChange={(onlyMe) => set({ ...where, onlyMe })} />
          <TemporaryChoice checked={where.temporary === true} onChange={(temporary) => set({ ...where, temporary })} forThread />
        </div>
      )}
      <ChangeDirectory value={choices.directory} current={thread.directory}
        door={where.kind === 'same' ? current === null ? null : { environmentId: current.id, threadId: thread.id }
          : where.kind === 'use' && where.id !== '' ? { environmentId: where.id, threadId: null } : null}
        onChange={(directory) => onChange({ directory })} />
      {where.kind === 'same' && current !== null && <WorkspaceInstructions environmentId={current.id} directory={choices.directory ?? thread.directory} {...(thread.source?.state==='failed'&&(choices.directory??thread.directory)===thread.directory?{recovery:{thread:thread.id,state:JSON.stringify([thread.source.state,thread.source.job?.id,thread.source.job?.state])}}:{})}/>}
    </div>
  );
}

/** The environment a choice comes to, as the sentence names it: "Main", "a new environment on host-3". */
export function whereWords(choices: Choices, thread: Thread, hosts: readonly PlaceHost[], environments: readonly PlaceEnvironment[], t: TFunction): string {
  const where = choices.where;
  if (where.kind === 'same') return thread.environment === null ? t('change.where.sameNone') : thread.environment.name;
  if (where.kind === 'use') return environments.find((place) => place.environment.id === where.id)?.environment.name ?? t('change.where.another');
  const host = where.hostId === null ? hosts.find((place) => place.automatic) : hosts.find((place) => place.host.id === where.hostId);
  return host === undefined ? t('change.sentence.inNew') : t('change.sentence.inNewOn', { host: host.host.name });
}

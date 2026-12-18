/** What Add machine does after the folder, and what the machine's page says of the same programs: the agent programs the machine
 * lists, a profile for each, and the sign-in as a provider.
 *
 * The installer lists the programs it found in the machine's own limits (`--programs found`). Once the machine is online and has
 * reported them, Add machine registers a profile for each listed program that has none on that machine, once. A program that says
 * it is signed in is registered as a provider by the system itself, from the machine's own report; one whose adapter cannot say
 * keeps the person's one press, which asks for the same registration. Every step is done once, and a second read of the machine
 * repeats none of them.
 */
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { Link } from '@tanstack/react-router';
import { LoaderCircle } from 'lucide-react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';

import { ReceiptAcknowledged } from '@/api/client';
import { acceptSuggestions, agentKey, agentQuery, listedSuggestions, machineKey, machineQuery, providerKey, readProvider, refreshProvider, registerAgent, registerProvider } from '@/api/resources';
import { CommandBox } from '@/features/resources/Facts';
import { useHarnessNames } from '@/features/resources/harnesses';
import { useMachineRefresh } from '@/features/resources/machines/LocalHarnessCommand';
import { installationOf } from '@/features/resources/machines/Installation';
import { readMachineFacts, type FoundHarness } from '@/features/resources/machines/facts';
import type { Agent, Machine, Provider, ProviderStatus } from '@/generated/api-types';
import { useActKey } from '@/lib/forms';
import { Button } from '@/ui/Button';
import { ErrorAlert } from '@/ui/ErrorState';

/** How often, and how many times, a new provider is asked whether its first refresh has come back from the machine. */
export const SIGN_IN_ASK_MS = 500;
export const SIGN_IN_ASKS = 20;

/** Waits until the provider is no longer as it was made: its status has moved or the machine's first observation has arrived. The
 * system asks the program once, as the provider is made, and what it finds is that first observation. */
async function untilFirstState(made: Provider): Promise<void> {
  for (let ask = 0; ask < SIGN_IN_ASKS; ask += 1) {
    await new Promise((resolve) => { setTimeout(resolve, SIGN_IN_ASK_MS); });
    try {
      const now = await readProvider(made.id);
      if (now.status !== made.status || now.facts_at !== made.facts_at) return;
    } catch { /* asked again */ }
  }
}

/** What the provider came to hold: models, none that the program lists, or no sign-in the program could be asked with. */
function modelsOf(provider: Provider): 'ok' | 'none' | 'failed' {
  if (provider.status === 'ready') return 'ok';
  return provider.facts.credential === null ? 'failed' : 'none';
}

/** How often the machine is read again while the system registers a sign-in. */
export const SIGN_IN_READ_AGAIN_MS = 2000;

/** How long the dialog says "Registering…" before it offers the press beside it. The system registers a sign-in as the
 * machine's report arrives, within a second or two; ten seconds is what the dialog already gives a provider's first answer
 * (`SIGN_IN_ASKS` x `SIGN_IN_ASK_MS`). After it the person can ask for the same registration, so nothing waits for ever. */
export const SIGN_IN_OVERDUE_MS = 10_000;

/** A listed program says it is signed in, has its profile, and has no provider yet, on a machine that keeps subscriptions. */
function signInPending(machine: Machine): boolean {
  if (!machine.roles.includes('provider')) return false;
  const facts = readMachineFacts(machine.facts);
  return facts.harnesses.some((program) => program.signIn?.state === 'signed_in'
    && machine.agents.some((agent) => agent.harness_kind === program.kind)
    && !machine.providers.some((one) => one.kind === 'subscription' && one.harness_kind === program.kind));
}

/** One listed program with what became of it here. */
export interface FirstProgram {
  program: FoundHarness;
  /** The person's profile for it on this machine, once there is one. */
  agent: { id: string; name: string } | null;
  /** The machine's subscription provider for it, once there is one, and what it says of itself. */
  provider: { id: string; status: ProviderStatus } | null;
  /** What reading the program's models gave: some were enabled, none were listed, or the program could not be asked (it is not signed in). */
  models: 'ok' | 'none' | 'failed' | null;
}

export interface FirstPrograms {
  /** The machine is online and has not yet reported its limits: the dialog waits for them. */
  checking: boolean;
  /** The machine has reported them and lists no program. */
  none: boolean;
  /** The command that lists what is found, as the machine's own installation spells it. */
  command: string | null;
  programs: FirstProgram[];
  /** Whether the machine keeps a subscription (the Provider role is on). */
  mayKeepSignIn: boolean;
  /** The profile can be made: the machine's home is known. */
  homeKnown: boolean;
  /** A program that says it is signed in has no provider yet, and the system is registering it: a thread started now would start without it. */
  registering: boolean;
  /** The system has not registered it within the time it usually takes: the press is offered beside the line. */
  overdue: boolean;
  /** Add machine makes the profiles, and the system registers a sign-in by itself: a sign-in that is not yet a provider is being made. */
  automatic: boolean;
  /** The machine's own ceiling for the agents' tools, as it reports it (`agent.max_sandbox`). */
  ceiling: string | null;
  /** The machine reads again, for the person's Check again. */
  recheck: ReturnType<typeof useMachineRefresh>;
  error: unknown;
  /** Asks the system to register the program's sign-in as a provider, as it does by itself for one that says it is signed in. */
  useSignIn: (program: FoundHarness) => void;
  /** Asks a provider again. */
  askAgain: (providerId: string) => void;
  signing: string | null;
  asking: boolean;
}

export function useFirstPrograms(machineId: string | undefined, online: boolean, wanted: boolean, home: string, automatic = true): FirstPrograms {
  const { t } = useTranslation();
  const cache = useQueryClient();
  const key = useActKey();
  // A profile is named after its program, so it waits for the programs' names (or for their not coming).
  const { kinds, title } = useHarnessNames(wanted);
  const named = kinds.isSuccess || kinds.isError;
  // While the system registers a sign-in the row is read again every few seconds: the one live notice of the provider can be lost.
  const row = useQuery({ ...machineQuery(machineId ?? ''), enabled: wanted && online && machineId !== undefined,
    refetchInterval: (query) => automatic && query.state.data !== undefined && signInPending(query.state.data) ? SIGN_IN_READ_AGAIN_MS : false });
  const machine: Machine | undefined = row.data;
  const facts = machine === undefined ? null : readMachineFacts(machine.facts);
  const reported = facts !== null && facts.policy !== null;
  const listed = useMemo(() => (facts !== null && reported ? facts.harnesses : []), [facts, reported]);
  // Where the machine lives is where its profile is made; failing that, the home the person chose for it, or their own.
  const homeId = machine?.home?.id ?? home;
  // What was made here is kept beside what the machine's row says, so that a slow row does not make anything twice.
  const [agents, setAgents] = useState<Record<string, Agent>>({});
  const [providers, setProviders] = useState<Record<string, { id: string; status: ProviderStatus; models: 'ok' | 'none' | 'failed' }>>({});
  const sent = useRef(new Set<string>());
  const makeAgent = useMutation({
    mutationFn: async (program: FoundHarness) => {
      const body = { home_id: homeId, harness_kind: program.kind, name: t('machines.agent.proposed', { harness: title(program.kind), machine: machine?.name ?? '' }),
        ...(program.path === '' ? {} : { profile: { attach: { binary: program.path } } }) };
      // A receipt without the content says the profile is made; the dialog reads it and goes on.
      let agent: Agent;
      try { agent = await registerAgent(machineId ?? '', body, key({ stage: 'profile', machine: machineId, ...body })); }
      catch (error) {
        if (!(error instanceof ReceiptAcknowledged)) throw error;
        agent = await cache.query(agentQuery(String(error.receipt.agent_id)));
      }
      return { program, agent };
    },
    onSuccess: ({ program, agent }) => {
      setAgents((current) => ({ ...current, [program.kind]: agent }));
      cache.setQueryData(agentKey(agent.id), agent);
      void cache.invalidateQueries({ queryKey: machineKey(machineId ?? '') });
    },
  });
  const { mutate: mutateAgent } = makeAgent;
  useEffect(() => {
    if (!automatic || !wanted || !online || !named || machine === undefined || !reported || homeId === '') return;
    for (const program of listed) {
      if (sent.current.has(program.kind) || machine.agents.some((agent) => agent.harness_kind === program.kind)) continue;
      sent.current.add(program.kind);
      mutateAgent(program);
    }
  }, [automatic, wanted, online, named, machine, reported, listed, homeId, mutateAgent]);

  /** Enables the models the program lists for its sign-in, as the provider's Models act does, then asks the provider again. */
  const readModels = async (providerId: string): Promise<{ provider: Provider; models: 'ok' | 'none' | 'failed' }> => {
    let models: 'ok' | 'none' | 'failed';
    try {
      const listed = await listedSuggestions(providerId);
      if (listed.length === 0) models = 'none';
      else { await acceptSuggestions(providerId, listed.map((row) => row.model_name)); models = 'ok'; }
    } catch { models = 'failed'; }
    return { provider: await refreshProvider(providerId), models };
  };
  /** The profile made here for the program, else the machine's own profile named after it, else any of its kind. */
  const agentOf = (kind: string) => agents[kind] ?? (() => {
    const same = (machine?.agents ?? []).filter((one) => one.harness_kind === kind);
    return same.find((one) => one.name.includes(` ${machine?.name ?? ''}`)) ?? same[0];
  })();
  const signIn = useMutation({
    mutationFn: async (program: FoundHarness) => {
      const agent = agentOf(program.kind);
      if (agent === undefined) throw new Error('The profile is not made yet.');
      const body = { kind: 'subscription' as const, home_id: homeId, agent_id: agent.id, name: t('machines.agent.proposed', { harness: title(program.kind), machine: machine?.name ?? '' }) };
      // A receipt without the content says the provider is made; it is read and the press goes on.
      let made: Provider;
      try { made = await registerProvider(machineId ?? '', body, key({ stage: 'provider', machine: machineId, ...body })); }
      catch (error) {
        if (!(error instanceof ReceiptAcknowledged)) throw error;
        made = await readProvider(String(error.receipt.provider_id));
      }
      // The system asks the program once as the provider is made, and switches on the models it lists: what is said of the
      // sign-in comes with the machine's first answer, and nothing is said before it.
      await untilFirstState(made);
      const provider = await readProvider(made.id);
      return { program, provider, models: modelsOf(provider) };
    },
    onSuccess: ({ program, provider, models }) => {
      setProviders((current) => ({ ...current, [program.kind]: { id: provider.id, status: provider.status, models } }));
      cache.setQueryData(providerKey(provider.id), provider);
      void cache.invalidateQueries({ queryKey: machineKey(machineId ?? '') });
    },
  });
  const ask = useMutation({
    mutationFn: (providerId: string) => readModels(providerId),
    onSuccess: ({ provider, models }) => {
      setProviders((current) => Object.fromEntries(Object.entries(current).map(([kind, one]) => [kind, one.id === provider.id ? { id: provider.id, status: provider.status, models } : one])));
      cache.setQueryData(providerKey(provider.id), provider);
      void cache.invalidateQueries({ queryKey: machineKey(machineId ?? '') });
    },
  });
  const recheck = useMachineRefresh(machineId ?? '');

  const programs = listed.map((program): FirstProgram => {
    const agent = agentOf(program.kind) ?? null;
    const own = machine?.providers.find((one) => one.kind === 'subscription' && one.harness_kind === program.kind);
    const made = providers[program.kind] ?? null;
    const provider = made === null ? (own === undefined ? null : { id: own.id, status: own.status }) : { id: made.id, status: made.status };
    return { program, agent: agent === null ? null : { id: agent.id, name: agent.name }, provider, models: made?.models ?? null };
  });
  const installation = machine === undefined ? null : machine.installation ?? installationOf(machine.facts);
  const pending = automatic && machine?.roles.includes('provider') === true && programs.some((one) => one.agent !== null && one.provider === null && one.program.signIn?.state === 'signed_in');
  const [waiting, setWaiting] = useState({ on: false, overdue: false });
  if (waiting.on !== pending) setWaiting({ on: pending, overdue: false });
  useEffect(() => {
    if (!pending) return;
    const timer = setTimeout(() => setWaiting((now) => (now.on ? { on: true, overdue: true } : now)), SIGN_IN_OVERDUE_MS);
    return () => clearTimeout(timer);
  }, [pending]);
  const command = installation?.commands.policy.endsWith(' policy') === true ? `${installation.commands.policy.slice(0, -' policy'.length)} programs use-found` : null;
  return {
    checking: wanted && online && !reported,
    none: wanted && online && reported && listed.length === 0,
    command, programs,
    mayKeepSignIn: machine?.roles.includes('provider') === true,
    homeKnown: homeId !== '',
    registering: pending && !waiting.overdue,
    overdue: pending && waiting.overdue,
    automatic,
    ceiling: typeof facts?.policy?.['agent.max_sandbox'] === 'string' ? facts.policy['agent.max_sandbox'] : null,
    recheck,
    error: makeAgent.error ?? signIn.error ?? ask.error,
    useSignIn: (program) => signIn.mutate(program),
    askAgain: (providerId) => ask.mutate(providerId),
    signing: signIn.isPending ? signIn.variables.kind : null,
    asking: ask.isPending,
  };
}

/** The base name of a program's file: what the person types to start it. */
export function programCommand(path: string): string {
  const parts = path.replace(/\\/gu, '/').split('/').filter((part) => part !== '');
  return (parts.at(-1) ?? path).replace(/\.(exe|cmd)$/iu, '');
}

/** What became of the machine's agent programs, one line each: found, profile made, and the sign-in with its one act. */
export function FirstProgramsLines({ machineName, first }: { machineName: string; first: FirstPrograms }) {
  const { t } = useTranslation();
  const { title } = useHarnessNames();
  if (first.checking) return <p role="status" className="flex items-center gap-2 text-sm text-text-muted"><LoaderCircle className="animate-spin" aria-hidden />{t('machines.add.programsChecking')}</p>;
  if (first.none) return <div className="flex min-w-0 flex-col items-start gap-2">
    <p role="status" className="text-sm text-text-muted">{t('machines.add.programsNone', { machine: machineName })}</p>
    {first.command !== null && <CommandBox command={first.command} label={t('machines.policy.copy')} />}
    <Button size="sm" pending={first.recheck.isPending} onClick={() => first.recheck.mutate()}>{t('machines.add.checkAgain')}</Button>
    {first.recheck.error !== null && <ErrorAlert error={first.recheck.error} />}
  </div>;
  return <div className="flex min-w-0 flex-col gap-2">
    {first.programs.map(({ program, agent, provider, models }) => {
      const name = program.version === '' || program.version === 'unknown' ? title(program.kind) : `${title(program.kind)} ${program.version}`;
      const signedIn = provider !== null && (provider.status === 'ready' || provider.status === 'exhausted');
      const said = program.signIn?.state ?? 'cannot_tell';
      return <div key={program.kind} className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1 text-sm">
        {agent === null && first.homeKnown && first.automatic ? <p role="status" className="flex items-center gap-2 text-text-muted"><LoaderCircle className="animate-spin" aria-hidden />{t('machines.add.programsProfile', { program: title(program.kind) })}</p>
          : agent === null ? <p role="status" className="text-text">{t('machines.add.programFound', { program: name })}</p>
            : signedIn ? <p role="status" className="text-text">{t('machines.add.signedIn', { program: name, machine: machineName })}</p>
            : first.signing === program.kind ? <p role="status" className="flex items-center gap-2 text-text-muted"><LoaderCircle className="animate-spin" aria-hidden />{t('machines.add.signInRegistering')}</p>
              : provider !== null && models === 'none' ? <>
                <p role="status" className="min-w-0 wrap-anywhere text-text">{t('machines.add.noModel', { program: name, machine: machineName })}</p>
                <Link to="/resources/providers/$id" params={{ id: provider.id }} search={{ tab: 'models' }} className="text-sm text-accent-text hover:underline">{t('machines.add.models')}</Link>
                <Button size="sm" pending={first.asking} onClick={() => first.askAgain(provider.id)}>{t('machines.add.checkAgain')}</Button></>
              : said === 'signed_in' ? <>
                <p role="status" className="min-w-0 wrap-anywhere text-text">{t('machines.add.signedIn', { program: name, machine: machineName })}</p>
                {provider === null && first.mayKeepSignIn && (first.automatic && !first.overdue
                  ? <p role="status" className="flex items-center gap-2 text-text-muted"><LoaderCircle className="animate-spin" aria-hidden />{t('machines.add.signInMaking')}</p>
                  // A sign-in the system registered once, and that was deleted since, is not registered again by itself: the page offers it.
                  : <Button size="sm" onClick={() => first.useSignIn(program)}>{t('machines.add.useSignIn')}</Button>)}</>
              : said === 'not_signed_in' ? <p role="status" className="min-w-0 wrap-anywhere text-text">{t('machines.add.notSignedIn', { program: name, machine: machineName, command: programCommand(program.path) })}</p>
              : provider !== null ? <>
                <p role="status" className="min-w-0 wrap-anywhere text-text">{t('machines.add.notSignedIn', { program: name, machine: machineName, command: programCommand(program.path) })}</p>
                <Button size="sm" pending={first.asking} onClick={() => first.askAgain(provider.id)}>{t('machines.add.checkAgain')}</Button></>
                : <><p role="status" className="min-w-0 text-text">{t('machines.add.programFound', { program: name })}</p>
                  {first.mayKeepSignIn && <Button size="sm" onClick={() => first.useSignIn(program)}>{t('machines.add.useSignIn')}</Button>}</>}
      </div>;
    })}
    {first.ceiling !== null && <p className="text-sm text-text-muted" data-tool-access>{t('machines.add.toolAccessIs', { level: t(`machines.add.toolAccessLevel.${first.ceiling}`, { defaultValue: first.ceiling }) })}</p>}
    {first.error !== null && first.error !== undefined && <ErrorAlert error={first.error} />}
  </div>;
}

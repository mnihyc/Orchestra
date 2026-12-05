/** The person's own machines that have no environment, as rows of the "Where it runs" list: never selectable, each saying why
 * and offering its act. A machine that is online with no directory for environments says so and leads to where one is added;
 * one that is offline says so and when it was last seen. Machines that have environments are listed by their environments.
 *
 * The start options already name every machine of the caller's and the environments on it; what is read besides is the
 * machine's own row (its directories and last time seen), only for a machine that has no environment, from the cache where
 * the machines pages already hold it.
 */
import { useQueries } from '@tanstack/react-query';
import { useNavigate } from '@tanstack/react-router';
import { Laptop } from 'lucide-react';
import { useTranslation } from 'react-i18next';

import { machineQuery } from '@/api/resources';
import { allowedRoots, readMachineFacts } from '@/features/resources/machines/facts';
import type { BindingMachine, Machine } from '@/generated/api-types';
import { Button } from '@/ui/Button';
import { RelativeTime } from '@/ui/RelativeTime';

import type { PlaceRow } from './PlacePicker';

/** An own machine that is a place a thread could run on, and has no environment yet. */
export const withoutEnvironment = (machines: readonly BindingMachine[]): BindingMachine[] =>
  machines.filter((entry) => entry.machine.placement === 'connected' && entry.environments.length === 0);

export function useOwnMachineRows(machines: readonly BindingMachine[], onLeave?: () => void): PlaceRow[] {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const lacking = withoutEnvironment(machines);
  const reads = useQueries({ queries: lacking.map((entry) => machineQuery(entry.machine.id)) });
  const go = (machine: Machine, tab: 'policy' | 'registered') => { onLeave?.(); void navigate({ to: '/resources/machines/$id', params: { id: machine.id }, search: { tab } }); };
  const rows: PlaceRow[] = [];
  lacking.forEach((entry, at) => {
    const machine = reads[at]?.data;
    // Until its own row is known, what it has is not: no row is better than a wrong one.
    if (machine?.status !== 'active' || !machine.roles.includes('environment')) return;
    const base = { id: `machine:${machine.id}`, name: machine.name, on: null, state: null, group: 'unavailable' as const, icon: <Laptop aria-hidden />, keywords: [machine.name] };
    if (!entry.machine.online) {
      rows.push({ ...base, reason: t('start.where.offline'),
        extra: machine.last_seen_at === null ? null : <span>{t('start.where.lastSeen')} <RelativeTime at={machine.last_seen_at} /></span> });
      return;
    }
    const facts = readMachineFacts(machine.facts);
    const folders = facts.policy === null ? 0 : allowedRoots(facts).length;
    rows.push(folders === 0
      ? { ...base, reason: t('start.where.noFolder'),
        act: <Button size="sm" variant="ghost" onClick={() => go(machine, 'policy')}>{t('start.where.addFolder')}</Button> }
      : { ...base, reason: t('start.where.noEnvironmentYet'),
        act: <Button size="sm" variant="ghost" onClick={() => go(machine, 'registered')}>{t('start.where.registerHere')}</Button> });
  });
  return rows;
}

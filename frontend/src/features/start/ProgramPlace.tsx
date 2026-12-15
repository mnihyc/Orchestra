/** One line where the agent's program does not run on the environment's own machine: where it runs, and where its tools do. */
import { useTranslation } from 'react-i18next';

import type { Resolved } from './choices';

export function ProgramPlaceLine({ resolved }: { resolved: Resolved }) {
  const { t } = useTranslation();
  const provider = resolved.provider;
  const isolation = resolved.arrangements.find((row) => row.type === resolved.arrangement)?.entry.isolation;
  if (provider === null || isolation?.harness_runs_in !== 'provider') return null;
  // Where the provider's own runtime is, when the server names it (a machine or a place); else it is the provider that runs it.
  const where = provider.entry.origin_machine?.name ?? provider.entry.home?.name ?? null;
  const machine = resolved.environment?.machine?.name ?? resolved.environment?.environment.name ?? null;
  const words = where === null
    ? machine === null ? t('start.where.runsWithOnly', { provider: provider.entry.provider.name }) : t('start.where.runsWith', { provider: provider.entry.provider.name, machine })
    : machine === null ? t('start.where.runsOnly', { where }) : t('start.where.runsOn', { where, machine });
  return <p className="text-sm text-text-muted" data-program-place>{words}</p>;
}

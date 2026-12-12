/** One line above the composer while the thread's provider cannot take a message, with what can be done about it.
 *
 * It shares the strip and the manner of the line for a machine that is away: what is sent is kept, the thread goes on by
 * itself when the provider is usable again, and the line says so once and leaves.
 */
import { useMutation, useQuery } from '@tanstack/react-query';
import { useTranslation } from 'react-i18next';

import { retryProvider } from '@/api/provider-plan';
import { providerQuery } from '@/api/resources';
import { openChange } from '@/features/change/target';
import type { ProviderStanding } from '@/features/thread/providerStanding';
import type { Thread } from '@/generated/api-types';
import { holds } from '@/lib/permissions';
import { Banner } from '@/ui/Banner';
import { Button } from '@/ui/Button';
import { ErrorAlert } from '@/ui/ErrorState';

export function ProviderStandingLine({ thread, standing }: { thread: Thread; standing: ProviderStanding }) {
  const { t } = useTranslation();
  const provider = thread.binding?.provider;
  // Only a provider that cannot take a message is read for its machine's name and what its manager may do.
  const read = useQuery({ ...providerQuery(provider?.id ?? ''), enabled: provider !== undefined });
  const check = useMutation({ mutationFn: () => retryProvider(provider?.id ?? '') });
  if (provider === undefined) return null;
  const machine = read.data?.machine?.name ?? '';
  const manages = read.data !== undefined && holds(read.data.access, 'provider.manage');
  const mayChoose = holds(thread.access, 'thread.manage');
  // A provider named for its machine ("Claude Code on my-laptop", as a machine's own sign-in is named) says the machine once.
  const named = machine !== '' && provider.name.split(/\s+/).includes(machine);
  const line = standing === 'signed_out'
    ? machine === '' || named ? t('providerStanding.signedOutHere', { provider: provider.name }) : t('providerStanding.signedOut', { provider: provider.name, machine })
    : t('providerStanding.refused', { provider: provider.name });
  return <div className="flex min-w-0 flex-col gap-2" data-provider-standing={standing}>
    <Banner tone="warning" className="rounded-md border" actionBelowOnMobile action={(standing === 'refused' && manages) || mayChoose ? <span className="flex flex-wrap items-center gap-2">
      {standing === 'refused' && manages && <Button size="sm" pending={check.isPending} onClick={() => check.mutate()}>{t('providerRecovery.checkSignIn')}</Button>}
      {mayChoose && <Button size="sm" onClick={() => openChange({ kind: 'thread', id: thread.id, name: thread.name }, { kind: 'switch', focus: 'provider' })}>{t('change.banner.switchProvider')}</Button>}
    </span> : undefined}>
      <span>{line}</span>
    </Banner>
    {check.error !== null && <ErrorAlert error={check.error} />}
  </div>;
}

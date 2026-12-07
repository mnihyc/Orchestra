/** Whether the provider a thread runs on can take a message, read from what the thread's own page already holds.
 *
 * A subscription whose program is not signed in waits for its sign-in (`needs_setup`); a provider whose sign-in or key
 * the vendor refused is in `error`. The thread keeps what is sent meanwhile and goes on by itself when the provider is
 * usable again, so the page says so in one line above the composer, as it does for a machine that is away, and says
 * once that it is back.
 */
import { useQuery } from '@tanstack/react-query';

import { parametersQuery } from '@/api/threads';
import type { Thread } from '@/generated/api-types';
import { useBackOnce } from '@/features/thread/machineAway';

export type ProviderStanding = 'signed_out' | 'refused';

/** The provider's status as the thread's page last read it: the live provider row first, the thread's own binding after. */
export function providerStatusOf(thread: Thread | null, live?: string | null): string | null {
  return live ?? thread?.binding?.provider.status ?? null;
}

/** How the provider stands for a thread that is bound to one, when it cannot take a message. */
export function providerStanding(thread: Thread | null, live?: string | null): ProviderStanding | null {
  const provider = thread?.binding?.provider;
  if (provider === undefined) return null;
  const status = providerStatusOf(thread, live);
  if (status === 'error') return 'refused';
  return status === 'needs_setup' && provider.kind === 'subscription' ? 'signed_out' : null;
}

/** The provider the thread's parameters hold, which the live provider row keeps current (no request of its own). */
export function useThreadProviderStatus(thread: Thread | null): string | null {
  const held = useQuery({ ...parametersQuery(thread?.id ?? ''), enabled: false });
  const provider = held.data?.provider;
  return provider !== undefined && provider !== null && provider.id === thread?.binding?.provider.id ? provider.status : null;
}

/** Said once, for ten seconds, when the provider that could not take a message is usable again. */
export function useProviderBack(thread: Thread | null, live: string | null): boolean {
  // The thread goes on by itself with what was kept: the turn it then begins does not end the line.
  return useBackOnce(providerStanding(thread, live) !== null, thread, false);
}

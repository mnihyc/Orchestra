/** The banner of a lost connection says what the server's own status file says happened since: a restart, or an update of its database that this page saw running. */
import type * as Live from '@/realtime/live';
import type * as Client from '@/api/client';
import { act, cleanup, screen } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { RealtimeSocket, SocketLike } from '@/realtime/socket';
import { createRealtimeSocket } from '@/realtime/socket';
import { InstallationProgress } from '@/features/admin/InstallationProgress';
import type { MigrationObservation } from '@/api/installationProgress';
import { show } from './support';

const state = vi.hoisted(() => ({ socket: null as RealtimeSocket | null, observation: null as MigrationObservation | null }));
vi.mock('@/realtime/live', async (original) => {
  const { useStore } = await import('zustand');
  return { ...await original<typeof Live>(), useSocketStatus: () => useStore(state.socket!.status) };
});
vi.mock('@/api/client', async (original) => ({ ...await original<typeof Client>(), readInstallationProgress: () => Promise.resolve(state.observation) }));

class Peer implements SocketLike {
  readyState = 0;
  onopen: (() => void) | null = null;
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onclose: ((event: { code: number }) => void) | null = null;
  onerror: (() => void) | null = null;
  send() { /* the server's side is not played here */ }
  close(code = 1000) { this.readyState = 3; this.onclose?.({ code }); }
  ready() { this.readyState = 1; this.onopen?.(); this.onmessage?.({ data: JSON.stringify({ op: 'ready', connection_id: 'c', user_id: 'u', build: 'b', heartbeat_secs: 25, server_time: new Date().toISOString(), access_expires_at: null }) }); }
}
let peers: Peer[];
const observed = (step: string, at: number, more: Partial<MigrationObservation> = {}): MigrationObservation => ({
  step, migration: null, description: null, migrations_done: step === 'waiting' ? null : 23, migrations_total: 23, rows_done: null, rows_total: null,
  detail: null, updated_at: new Date(at).toISOString(), elapsed_seconds: 0, retry_after_seconds: 1, ...more,
});
beforeEach(() => {
  vi.useFakeTimers(); vi.setSystemTime(new Date('2026-11-27T16:00:00Z'));
  peers = [];
  state.observation = null;
  state.socket = createRealtimeSocket({ token: () => 'test-access', renew: () => Promise.resolve(true), onSuspended: () => undefined,
    url: () => 'ws://localhost/test', random: () => 0.5, connect: () => { const peer = new Peer(); peers.push(peer); return peer; } });
  state.socket.start();
  peers[0]!.ready();
});
afterEach(() => { cleanup(); state.socket?.stop(); state.socket = null; vi.useRealTimers(); });

/** One more second of the outage: the status file is read again, and every attempt to connect is refused. */
const second = async () => {
  await act(async () => { await vi.advanceTimersByTimeAsync(1_000); });
  const last = peers.at(-1)!;
  if (last.readyState === 0) act(() => last.close(1006));
};

it('says a plain restart of the server is a restart', async () => {
  show(<InstallationProgress fallback="Reconnecting…" />);
  act(() => peers[0]!.close(1006));
  const lost = Date.now();
  await second();
  expect(screen.getByText('Reconnecting…')).toBeInTheDocument();
  state.observation = observed('waiting', lost + 1_500);
  await second(); await second();
  expect(screen.getByRole('status')).toHaveTextContent(/^Server starting…$/u);
  state.observation = observed('complete', lost + 3_200, { rows_done: 0 });
  await second(); await second();
  expect(screen.getByRole('status')).toHaveTextContent(/^Server restarted · reconnecting…$/u);
});

it('says the database was updated once it was seen updating during this outage', async () => {
  show(<InstallationProgress fallback="Reconnecting…" />);
  act(() => peers[0]!.close(1006));
  const lost = Date.now();
  state.observation = observed('schema', lost + 1_000, { migration: 23, migrations_done: 22, description: 'Model lists' });
  await second(); await second();
  expect(screen.getByRole('status')).toHaveTextContent(/^Updating database · migration 0023 \(23 of 23\)/u);
  state.observation = observed('complete', lost + 4_000, { rows_done: 0 });
  await second(); await second();
  expect(screen.getByRole('status')).toHaveTextContent(/^Database updated · reconnecting…$/u);
});

it('does not take an earlier start for one that came after the connection was lost', async () => {
  state.observation = observed('complete', Date.now() - 60_000, { rows_done: 0 });
  show(<InstallationProgress fallback="Reconnecting…" />);
  act(() => peers[0]!.close(1006));
  await second(); await second();
  expect(screen.getByText('Reconnecting…')).toBeInTheDocument();
});

/** "<environment> is back" is said for ten seconds, or until the next act, whichever comes first. */
import { act, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';

import { MACHINE_BACK_SHOWN_MS, useMachineBack } from '@/features/thread/machineAway';
import type { Thread } from '@/generated/api-types';

const thread = (status: 'running' | 'offline', extra: Partial<Thread> = {}) => ({ environment: { id: 'e1', name: 'Lab', status }, state: 'idle', blocked: null, current_turn_id: null, pending_inputs: 0, ...extra }) as unknown as Thread;

beforeEach(() => { vi.useFakeTimers(); });
afterEach(() => { vi.useRealTimers(); });

test('the line leaves by itself after ten seconds', () => {
  const view = renderHook(({ row }) => useMachineBack(row), { initialProps: { row: thread('offline') } });
  expect(view.result.current).toBe(false);
  view.rerender({ row: thread('running') });
  expect(view.result.current).toBe(true);
  act(() => { vi.advanceTimersByTime(MACHINE_BACK_SHOWN_MS - 1); });
  expect(view.result.current).toBe(true);
  act(() => { vi.advanceTimersByTime(2); });
  expect(view.result.current).toBe(false);
});

test('the line leaves at the next act before the ten seconds are over', () => {
  const view = renderHook(({ row }) => useMachineBack(row), { initialProps: { row: thread('offline') } });
  view.rerender({ row: thread('running') });
  expect(view.result.current).toBe(true);
  act(() => { vi.advanceTimersByTime(3_000); });
  view.rerender({ row: thread('running', { pending_inputs: 1 }) });
  expect(view.result.current).toBe(false);
});

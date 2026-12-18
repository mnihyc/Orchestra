/** A recent list read after the last change is not read again when its bar is shown again; a change that came since makes it read once. */
import { afterEach, expect, it, vi } from 'vitest';
import { recentListFreshness } from '@/features/navigation/useRecentUpdates';
import { tellUserEvent } from '@/realtime/stores/user';

afterEach(() => { vi.useRealTimers(); });

it('keeps a list that nothing changed since it was read, and reads again after a visit or a resumed connection', () => {
  vi.useFakeTimers();
  vi.setSystemTime(10_000);
  expect(recentListFreshness({ state: { dataUpdatedAt: 10_000 } })).toBe(Infinity);
  vi.setSystemTime(20_000);
  tellUserEvent('recents', {});
  expect(recentListFreshness({ state: { dataUpdatedAt: 10_000 } })).toBe(0);
  expect(recentListFreshness({ state: { dataUpdatedAt: 20_001 } })).toBe(Infinity);
  vi.setSystemTime(30_000);
  tellUserEvent('connected', { resumed: false });
  expect(recentListFreshness({ state: { dataUpdatedAt: 20_001 } })).toBe(Infinity);
  tellUserEvent('connected', { resumed: true });
  expect(recentListFreshness({ state: { dataUpdatedAt: 20_001 } })).toBe(0);
});

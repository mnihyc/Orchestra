/** The status line's one clock: the time since the turn started while the agent works, and since the oldest waiting request while it waits for a person. */
import { describe, expect, it } from 'vitest';

import { turnClockMs } from '@/features/timeline/turnTime';

const START = Date.parse('2026-12-03T08:00:00.000Z');
const turn = (more: { waiting_since?: string | null; waited_ms?: number } = {}) => ({ started_at: '2026-12-03T08:00:00.000Z', completed_at: null, waiting_since: null, waited_ms: 0, ...more });

describe('the clock of a turn that is at it', () => {
  it('counts the time since the turn started working, ticking with the clock it is given', () => {
    expect(turnClockMs(turn(), START + 11_000)).toBe(11_000);
    expect(turnClockMs(turn(), START + 7 * 60_000)).toBe(420_000);
  });

  it('counts the time since the oldest waiting request while the turn waits for a person, however long the turn has run', () => {
    const waiting = turn({ waiting_since: '2026-12-03T08:05:00.000Z' });
    expect(turnClockMs(waiting, START + 5 * 60_000 + 11_000)).toBe(11_000);
    expect(turnClockMs(waiting, START + 7 * 60_000)).toBe(120_000);
  });

  it('does not take the time already waited off the working clock, so that a reload reads the same as the page that stayed open', () => {
    expect(turnClockMs(turn({ waited_ms: 240_000 }), START + 7 * 60_000)).toBe(420_000);
  });

  it('has no clock before the turn has started', () => {
    expect(turnClockMs({ ...turn(), started_at: null }, START)).toBeNull();
  });
});

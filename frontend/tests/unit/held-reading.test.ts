/** While the sent message is held at the top, the jump button waits until the reader moves or rows stand below the view. */
import { expect, it } from 'vitest';
import { heldReading } from '@/features/thread/replyRoom';

const box = (scrollTop: number, scrollHeight: number) => ({ scrollTop, clientHeight: 600, scrollHeight });

it('says nothing moved and nothing below while the view stands at the held place over the room', () => {
  // 1,000 px of rows, a spacer of 600 px under them, the message held at 400 px.
  expect(heldReading(box(400, 1_600), 600, 400)).toEqual({ moved: false, below: false });
  expect(heldReading(box(404, 1_600), 600, 400)).toEqual({ moved: false, below: false });
});

it('says the reader moved when the view is away from the held place', () => {
  expect(heldReading(box(200, 1_600), 600, 400).moved).toBe(true);
  expect(heldReading(box(520, 1_600), 600, 400).moved).toBe(true);
});

it('says rows stand below when the reply is longer than the view', () => {
  // The reply made the rows 1,500 px: the view shows up to 1,000 px of them.
  expect(heldReading(box(400, 1_500), 0, 400)).toEqual({ moved: false, below: true });
});

/** A row measured while the page has not yet been told where the reader is does not take the reader back to where they were. */
import { describe, expect, it } from 'vitest';
import { browserKeepsRow, compensatesMeasurement } from '@/ui/VirtualList';

const belief = (offset: number, more: Partial<{ adjustments: number; backward: boolean }> = {}) => ({ offset, adjustments: 0, backward: false, ...more });

it('makes good a row measured above the fold, as the library does, while the element is where the page believes it is', () => {
  expect(compensatesMeasurement({ start: 100, end: 400, first: true }, belief(2_000), 2_000)).toBe(true);
  expect(compensatesMeasurement({ start: 2_100, end: 2_400, first: true }, belief(2_000), 2_000)).toBe(false);
  expect(compensatesMeasurement({ start: 100, end: 400, first: false }, belief(2_000), 2_000)).toBe(true);
  // A row that spans the fold changes size below it; a reader who moves backward is not carried by what they pass.
  expect(compensatesMeasurement({ start: 1_900, end: 2_200, first: false }, belief(2_000), 2_000)).toBe(false);
  expect(compensatesMeasurement({ start: 100, end: 400, first: false }, belief(2_000, { backward: true }), 2_000)).toBe(false);
});

it('waits while a late scroll event leaves the element somewhere else than the page believes', () => {
  // The Home key's smooth scroll was reported at 2321 and has since reached the top: rows measured for the old place wait for the event.
  expect(compensatesMeasurement({ start: 100, end: 400, first: true }, belief(2_321), 0)).toBe(false);
  expect(compensatesMeasurement({ start: 100, end: 400, first: false }, belief(2_321), 0)).toBe(false);
  // Within a pixel is the same place.
  expect(compensatesMeasurement({ start: 100, end: 400, first: true }, belief(2_000), 2_000.5)).toBe(true);
  // Without an element there is nothing to disagree with.
  expect(compensatesMeasurement({ start: 100, end: 400, first: true }, belief(2_000), null)).toBe(true);
});

describe('what is left to the browser when the virtualizer means to write a place', () => {
  const rest = { follow: true, yielding: false, atEnd: false, asked: false, anchoring: true, top: 3000, adjustments: 612 };
  it('leaves a reader who moved away from the end by hand and rests in the history where the browser keeps their row', () => {
    expect(browserKeepsRow(rest)).toBe(true);
  });
  it('leaves a reader whose hand is moving the list now', () => {
    expect(browserKeepsRow({ ...rest, yielding: true, atEnd: true, adjustments: 0 })).toBe(true);
  });
  it('still follows the end for a reader at the end, and writes what somebody asked for, at the very top, and where the browser does not anchor', () => {
    expect(browserKeepsRow({ ...rest, atEnd: true })).toBe(false);
    expect(browserKeepsRow({ ...rest, asked: true })).toBe(false);
    expect(browserKeepsRow({ ...rest, top: 0 })).toBe(false);
    expect(browserKeepsRow({ ...rest, anchoring: false })).toBe(false);
    expect(browserKeepsRow({ ...rest, follow: false })).toBe(false);
    expect(browserKeepsRow({ ...rest, adjustments: 0 })).toBe(false);
  });
});

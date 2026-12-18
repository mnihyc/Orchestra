/** A part fetched on demand is drawn at once once it has arrived, with no fallback in its place; a drawing that began without it keeps what it holds. */
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import { Suspense, useState } from 'react';
import { afterEach, expect, it } from 'vitest';

import { lazyPart, useArrived } from '@/features/files/lazy';

afterEach(cleanup);

/** A part whose module arrives when the test says so. */
function slowPart() {
  let arrive: () => void = () => undefined;
  const wait = new Promise<void>((resolve) => { arrive = resolve; });
  let drawn = 0;
  function Counter({ label }: { label: string }) {
    const [count, setCount] = useState(0);
    drawn += 1;
    return <button type="button" onClick={() => setCount(count + 1)}>{label} {count}</button>;
  }
  const part = lazyPart<{ label: string }>(async () => { await wait; return { default: Counter }; });
  return { part, arrive: () => arrive(), drawn: () => drawn };
}

it('draws a part that has arrived at once, with no fallback in its place', async () => {
  const { part, arrive } = slowPart();
  const Part = part;
  const first = render(<Suspense fallback={<p>on its way</p>}><Part label="first" /></Suspense>);
  expect(screen.getByText('on its way')).toBeTruthy();
  arrive();
  await screen.findByRole('button', { name: 'first 0' });
  first.unmount();
  // The next drawing has the part in hand: nothing stands in its place, not even for a moment.
  render(<Suspense fallback={<p>on its way</p>}><Part label="second" /></Suspense>);
  expect(screen.queryByText('on its way')).toBeNull();
  expect(screen.getByRole('button', { name: 'second 0' })).toBeTruthy();
});

it('keeps what a drawing holds when the part arrives after it began, and draws no second copy', async () => {
  const { part, arrive } = slowPart();
  const Part = part;
  const view = render(<Suspense fallback={<p>on its way</p>}><Part label="held" /></Suspense>);
  arrive();
  const button = await screen.findByRole('button', { name: 'held 0' });
  act(() => button.click());
  expect(screen.getByRole('button', { name: 'held 1' })).toBeTruthy();
  // Drawn again for another reason, the part is the same one: its state stays.
  view.rerender(<Suspense fallback={<p>on its way</p>}><Part label="held" /></Suspense>);
  expect(screen.getByRole('button', { name: 'held 1' })).toBeTruthy();
});

it('says whether a part has arrived, asks for it if it has not, and counts a part that failed as settled', async () => {
  const { part, arrive } = slowPart();
  const lost = lazyPart<object>(() => Promise.reject(new Error('the file did not come')));
  const Probe = ({ of }: { of: Parameters<typeof useArrived>[0] }) => <p>{useArrived(of) ? 'arrived' : 'waiting'}</p>;
  render(<Probe of={part} />);
  expect(screen.getByText('waiting')).toBeTruthy();
  expect(part.arrived()).toBe(false);
  arrive();
  await waitFor(() => expect(screen.getByText('arrived')).toBeTruthy());
  expect(part.arrived()).toBe(true);
  cleanup();
  render(<Probe of={lost} />);
  await waitFor(() => expect(screen.getByText('arrived')).toBeTruthy());
  // The part itself is not in hand: drawing it fetches it again and says the failure.
  expect(lost.arrived()).toBe(false);
});

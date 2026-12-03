/** The round button that goes to the end stands in a row of its own and counts only the rows that came below. */
import { cleanup, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, expect, it, vi } from 'vitest';

import { FollowButton } from '@/features/thread/FollowButton';
import { i18n } from '@/i18n';
import { show } from './support';

afterEach(() => { cleanup(); });

it('puts the round button in a row of its own, with a count only for rows that came below', async () => {
  const go = vi.fn();
  const view = show(<FollowButton shown away={0} onClick={go} />);
  const button = screen.getByRole('button', { name: i18n.t('timeline.jump') });
  // It stands in the flow, in the conversation's corner above the composer: nothing is laid under it.
  const row = view.container.querySelector('[data-follow-row]');
  expect(row).not.toBeNull();
  expect(row).not.toHaveClass('absolute');
  expect(row?.firstElementChild).toHaveClass('justify-end');
  expect(view.container.textContent).toBe('');
  await userEvent.click(button);
  expect(go).toHaveBeenCalledOnce();
  view.rerender(<FollowButton shown away={3} onClick={go} />);
  expect(screen.getByRole('button', { name: i18n.t('timeline.newBelow', { count: 3 }) })).toBeVisible();
  expect(view.container.textContent).toBe('3');
});

it('keeps the row, and its size, when the reader is at the end and there is no button', () => {
  const view = show(<FollowButton shown={false} away={0} onClick={vi.fn()} />);
  expect(view.container.querySelector('[data-follow-row]')).not.toBeNull();
  expect(screen.queryByRole('button')).toBeNull();
});

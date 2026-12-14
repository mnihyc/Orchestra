/** The round button that goes to the end floats at the reading column's right and counts only the rows that came below. */
import { cleanup, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, expect, it, vi } from 'vitest';

import { FollowButton } from '@/features/thread/FollowButton';
import { i18n } from '@/i18n';
import { show } from './support';

afterEach(() => { cleanup(); });

it('floats the round button at the reading column\'s right, with a count only for rows that came below', async () => {
  const go = vi.fn();
  const view = show(<FollowButton away={0} onClick={go} />);
  const button = screen.getByRole('button', { name: i18n.t('timeline.jump') });
  // It floats: it takes no room in the flow, so showing and hiding it changes no height; only the button itself takes the pointer.
  const row = view.container.querySelector('[data-follow-row]');
  expect(row).not.toBeNull();
  expect(row).toHaveClass('absolute', 'pointer-events-none');
  expect(row?.firstElementChild).toHaveClass('justify-end');
  expect(button.parentElement).toHaveClass('pointer-events-auto');
  expect(view.container.textContent).toBe('');
  await userEvent.click(button);
  expect(go).toHaveBeenCalledOnce();
  view.rerender(<FollowButton away={3} onClick={go} />);
  expect(screen.getByRole('button', { name: i18n.t('timeline.newBelow', { count: 3 }) })).toBeVisible();
  expect(view.container.textContent).toBe('3');
});

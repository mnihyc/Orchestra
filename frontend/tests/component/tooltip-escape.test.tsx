/** A tooltip never takes a key from a list or a dialog that is open: with one open, the first Escape closes it, whichever control holds the keyboard. */
import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { expect, it } from 'vitest';

import { Button } from '@/ui/Button';
import { Popover } from '@/ui/Popover';
import { Tooltip } from '@/ui/Tooltip';
import { show } from './support';

function Chip() {
  const [open, setOpen] = useState(false);
  return <Popover label="Model" open={open} onOpenChange={setOpen} trigger={<Button reason="Model: GPT Sol (A)">Model</Button>}>
    <ul role="menu" aria-label="Model"><li role="none"><Button role="menuitemradio" aria-checked reason="The model in force, as the provider names it">GPT Sol (A)</Button></li></ul>
  </Popover>;
}

it('closes an open list on the first Escape although a control in it shows a tooltip', async () => {
  const user = userEvent.setup();
  show(<Chip />);
  await user.click(screen.getByRole('button', { name: 'Model' }));
  const row = await screen.findByRole('menuitemradio', { name: 'GPT Sol (A)' });
  await user.hover(row);
  expect(await screen.findByRole('tooltip')).toHaveTextContent('The model in force');
  await user.keyboard('{Escape}');
  await waitFor(() => expect(screen.queryByRole('menu', { name: 'Model' })).not.toBeInTheDocument());
});

it('still takes the Escape itself where nothing else is open', async () => {
  const user = userEvent.setup();
  show(<Tooltip content="What this does"><Button>Act</Button></Tooltip>);
  await user.tab();
  expect(await screen.findByRole('tooltip')).toHaveTextContent('What this does');
  await user.keyboard('{Escape}');
  await waitFor(() => expect(screen.queryByRole('tooltip')).not.toBeInTheDocument());
});

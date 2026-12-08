/** Escape closes what is open on top: a picker inside a dialog closes alone, with the dialog and what was typed kept, and the
 * very next Escape closes the dialog; the picker's own control does not take that one with a hint it opens on getting the keyboard back. */
import { cleanup, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { afterEach, expect, it } from 'vitest';

import { ChoiceChip } from '@/features/composer/PickList';
import { Dialog } from '@/ui/Dialog';
import { Input } from '@/ui/Input';
import { show, skipOverflowFallback } from './support';

skipOverflowFallback();
afterEach(() => { cleanup(); });

function Setup() {
  const [open, setOpen] = useState(true);
  const [name, setName] = useState('');
  return <>
    <button type="button" onClick={() => setOpen(true)}>Open setup</button>
    <Dialog open={open} onOpenChange={setOpen} title="New thread">
      <Input label="Name" value={name} onChange={(event) => setName(event.target.value)} />
      {['Agent', 'Model'].map((what) => <ChoiceChip key={what} what={what} value="Example" title="Example agent" control={what.toLowerCase()}
        groups={[{ id: 'all', label: null, rows: [{ id: 'one', name: 'Example', checked: true }, { id: 'two', name: 'Other' }] }]} onChoose={(_row, close) => close()} />)}
    </Dialog>
  </>;
}

for (const picker of ['Agent', 'Model']) it(`closes the ${picker} picker with one Escape, keeps the dialog and the typed name, and closes the dialog with the next`, async () => {
  const user = userEvent.setup();
  show(<Setup />);
  await user.type(await screen.findByRole('textbox', { name: 'Name' }), 'start-name');
  await user.click(screen.getByRole('button', { name: new RegExp(`^${picker}: Example`) }));
  expect(await screen.findByRole('menu', { name: picker })).toBeInTheDocument();
  await user.keyboard('{Escape}');
  await waitFor(() => expect(screen.queryByRole('menu')).toBeNull());
  expect(screen.getByRole('dialog', { name: 'New thread' })).toBeInTheDocument();
  expect(screen.getByRole('textbox', { name: 'Name' })).toHaveValue('start-name');
  // The keyboard went back to the control quietly: no hint stands there to take the next Escape.
  expect(screen.queryByRole('tooltip')).toBeNull();
  await user.keyboard('{Escape}');
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'New thread' })).toBeNull());
});

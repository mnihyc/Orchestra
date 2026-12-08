/** A section's link names the panel it controls only while that panel is in the document. */
import { cleanup, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, expect, it } from 'vitest';

import { DetailSections } from '@/features/resources/DetailSections';
import { show } from './support';

afterEach(cleanup);

it('names a section panel from its link once the panel is drawn, and never a panel that is not there', async () => {
  show(<DetailSections label="Parts of the machine" sections={[
    { value: 'general', label: 'General', panel: <p>General content</p> },
    { value: 'policy', label: 'Policy', panel: <p>Policy content</p> },
    { value: 'ports', label: 'Ports', panel: <p>Ports content</p> },
  ]} />);
  const link = (name: string) => screen.getByRole('link', { name, exact: true });
  const controlled = (name: string) => { const id = link(name).getAttribute('aria-controls'); return id === null ? null : document.getElementById(id); };
  // The section in view is drawn; the others are drawn when they are opened, and until then nothing is named for them.
  expect(controlled('General')).toHaveTextContent('General content');
  for (const name of ['Policy', 'Ports']) expect(link(name)).not.toHaveAttribute('aria-controls');
  await userEvent.click(link('Policy'));
  expect(controlled('Policy')).toHaveTextContent('Policy content');
  expect(link('Ports')).not.toHaveAttribute('aria-controls');
  // A section that was left is kept, out of view: its link still names an element of the document.
  expect(controlled('General')).toHaveTextContent('General content');
  for (const one of screen.getAllByRole('link')) {
    const id = one.getAttribute('aria-controls');
    if (id !== null) expect(document.getElementById(id)).not.toBeNull();
  }
});

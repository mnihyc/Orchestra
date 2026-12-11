/** A dialog whose primary act cannot be pressed says why, in the footer and on the act itself. */
import { screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, it, vi } from 'vitest';
import type * as Resources from '@/api/resources';
import { AddAgentDialog } from '@/features/resources/agents/AddAgent';
import { EditDialog } from '@/features/resources/EditDialog';
import { EditMcp } from '@/features/resources/mcp/Edit';
import { EditMount } from '@/features/resources/mounts/Edit';
import { PoolDialog } from '@/features/resources/pools/PoolDialog';
import { AddSkill } from '@/features/resources/skills/SkillDialog';
import { i18n } from '@/i18n';
import { show, skipOverflowFallback } from './support';

skipOverflowFallback();

vi.mock('@/api/resources', async (load) => ({ ...await load<typeof Resources>(),
  harnessKindsQuery: { queryKey: ['reasons-kinds'], queryFn: () => Promise.resolve([]) },
  machinesQuery: { queryKey: ['reasons-machines'], queryFn: () => Promise.resolve([]) },
}));
vi.mock('@/features/resources/HomePicker', () => ({ HomePicker: () => <div /> }));

const t = (key: string) => i18n.t(key);
/** The act, its reason read as its accessible description, and the same sentence quiet in the footer. */
function expectReason(dialog: HTMLElement, act: string, reason: string) {
  const button = within(dialog).getByRole('button', { name: act });
  expect(button).toHaveAttribute('aria-disabled', 'true');
  expect(button).toHaveAccessibleDescription(reason);
  expect(dialog.querySelector('footer [data-footer-reason]')).toHaveTextContent(reason);
}

function frame(props: { changed: boolean; valid?: boolean; waits?: string }) {
  show(<EditDialog title="Edit thing" changed={props.changed} valid={props.valid ?? true} waits={props.waits} pending={false} error={null} onSave={vi.fn()} onClose={vi.fn()}><div /></EditDialog>);
  return screen.getByRole('dialog');
}

it('says nothing has changed yet when an edit is valid and unchanged', () => {
  expectReason(frame({ changed: false }), t('resources.edit.save'), t('resources.edit.unchanged'));
});
it('says what the kind waits for when what is typed is not valid', () => {
  expectReason(frame({ changed: true, valid: false, waits: 'Give it a name' }), t('resources.edit.save'), 'Give it a name');
});
it('gives one general sentence when the kind says nothing', () => {
  expectReason(frame({ changed: true, valid: false }), t('resources.edit.save'), t('resources.edit.missing'));
});
it('gives no reason when the act can be pressed', () => {
  const dialog = frame({ changed: true });
  expect(dialog.querySelector('[data-footer-reason]')).toBeNull();
  const button = within(dialog).getByRole('button', { name: t('resources.edit.save') });
  expect(button).not.toHaveAttribute('aria-disabled');
  expect(button).not.toHaveAccessibleDescription();
});

it('Add agent profile names the first thing it waits for', async () => {
  show(<AddAgentDialog onClose={vi.fn()} />);
  expectReason(await screen.findByRole('dialog'), t('agents.add.submit'), t('agentCreation.why.program'));
});
it('Add MCP server asks for a name first, then a place', async () => {
  show(<EditMcp onClose={vi.fn()} />);
  const dialog = screen.getByRole('dialog');
  expectReason(dialog, t('common.add'), t('resourceDetails.mcp.waitsName'));
  await userEvent.type(within(dialog).getByRole('textbox', { name: t('resources.edit.name') }), 'search-tools');
  expectReason(dialog, t('common.add'), t('resources.edit.waitsHome'));
});
it('Add mount asks for a name, then the path in the environment', async () => {
  show(<EditMount onClose={vi.fn()} />);
  const dialog = screen.getByRole('dialog');
  expectReason(dialog, t('resources.edit.save'), t('resources.edit.waitsName'));
  await userEvent.type(within(dialog).getByRole('textbox', { name: t('resources.edit.name') }), 'cache');
  expectReason(dialog, t('resources.edit.save'), t('resourceDetails.mount.waitsTarget'));
});
it('Add skill asks for the archive first', () => {
  show(<AddSkill onClose={vi.fn()} />);
  expectReason(screen.getByRole('dialog'), t('common.add'), t('resourceDetails.skill.waits.upload'));
});
it('New pool asks for a name', () => {
  show(<PoolDialog initial={{ kind: 'host', home: { id: 'home', name: 'Target home' } }} onClose={vi.fn()} />);
  expectReason(screen.getByRole('dialog'), t('pools.create'), t('pools.waitsName'));
});

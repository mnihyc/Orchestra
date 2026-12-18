/** A failed stored-state read is a recoverable error, not an endless loading state; a unit whose environment cannot be opened
 * (its place is in the Trash) is no link to a page that would not open. */
import { collectionQuery } from '@/api/collection';
import { screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect,it,vi } from 'vitest';
import { HostRuntimes } from '@/features/resources/hosts/Runtimes';
import type { Host,Runtime } from '@/generated/api-types';
import { i18n } from '@/i18n';
import { detailEnvironment, detailTemplate } from './resource-detail-fixtures';
import { show } from './support';
const read=vi.hoisted(()=>vi.fn<()=>Promise<Runtime[]>>());
vi.mock('@/api/resources',async(loadOriginal)=>({...await loadOriginal<object>(),hostRuntimesPageQuery:(id: string,q: string)=>collectionQuery(['host-runtimes',id],q,async()=>({items:(await read()).filter(row=>q===''||row.environment?.name.includes(q)),next_cursor:null})),hostRuntimesQuery:()=>({queryKey:['host-runtimes','host'],queryFn:read}),removeHostRuntime:vi.fn(),stopHostRuntime:vi.fn()}));
vi.mock('@/features/help/Hint',()=>({Hint:()=>null}));
it('names the failed read and offers Retry, then shows the recovered stored state',async()=>{
  read.mockRejectedValueOnce(new Error('The stored runtime report could not be read.')).mockResolvedValueOnce([]);
  const user=userEvent.setup();show(<HostRuntimes host={{id:'host'} as Host}/>);
  expect(await screen.findByText(i18n.t('hosts.runtimes.title'))).toBeVisible();
  expect(await screen.findByRole('alert')).toHaveTextContent(i18n.t('errors.page'));
  await user.click(screen.getByRole('button',{name:i18n.t('common.tryAgain')}));
  expect(await screen.findByText('Nothing runs on it')).toBeVisible();expect(read).toHaveBeenCalledTimes(2);
});

it('names a unit whose environment\'s place is in the Trash without a link to its page, and says it is in the Trash', async () => {
  const environment = (id: string, name: string) => ({ id, name, address: detailEnvironment.address, owner: detailEnvironment.owner,
    placement: detailEnvironment.placement, ports_exposed: false, status: 'stopped' as const });
  const unit = (id: string, name: string, inTrash: boolean): Runtime => ({ id, host_id: 'host', kind: 'environment', driver: 'docker', generation: 1,
    environment: environment(`environment-${id}`, name), provider: null, machine: null, state: 'stopped', state_detail: null, unit_name: `unit-${id}`,
    successor_of: null, template: detailTemplate, remove_at: null, last_active_at: null, network: detailEnvironment.network, updates: 0,
    ...(inTrash ? { in_trash: true } : {}) });
  read.mockResolvedValueOnce([unit('open', 'Open workspace', false), unit('kept', 'Kept workspace', true)]);
  show(<HostRuntimes host={{id:'host'} as Host}/>);
  expect(await screen.findByRole('link', { name: 'Open workspace' })).toBeVisible();
  expect(screen.getByText('Kept workspace')).toBeVisible();
  expect(screen.queryByRole('link', { name: 'Kept workspace' })).not.toBeInTheDocument();
  expect(screen.getAllByText(i18n.t('hosts.runtimes.inTrash'))).toHaveLength(1);
});

/** Enrollment is explicit, scoped to the consented choices, and honest about the installation. */
import type * as GatewayApi from '@/api/gateways';
import { act,screen,waitFor,within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReactNode } from 'react';
import { beforeEach,expect,it,vi } from 'vitest';
import { createHostToken,createMachineToken } from '@/api/resources';
import type * as ResourcesApi from '@/api/resources';
import type { HomePickerProps } from '@/features/resources/HomePicker';
import { AddMachineDialog,commandFor } from '@/features/resources/machines/Enrollment';
import { AddHostDialog } from '@/features/resources/hosts/AddHost';
import type { EnrollmentToken,Host,Machine,MachineEnrollmentTokenCreateBody } from '@/generated/api-types';
import { i18n,setLocale } from '@/i18n';
import { show, skipOverflowFallback } from './support';

// These form and command cases use complete values; a browser proves overflow layout.
skipOverflowFallback();

const info=vi.hoisted(()=>({secure:true,public_url:'https://orch.example',configure:undefined as string|undefined}));
vi.mock('@/api/gateways', async (load) => ({ ...await load<typeof GatewayApi>(),
  gatewayCatalogueQuery: { queryKey: ['enrollment-gateway-catalogue'], queryFn: () => Promise.resolve({ revision: 'fixture', gateways: [{ id: 'asia', label: 'Asia tools', region: 'Asia', endpoints: [{ url: 'wss://asia.gateway.example.test', trust: 'pinned' as const }] }] }) },
}));
vi.mock('@/features/help/open',async (loadOriginal) => ({ ...await loadOriginal<object>(),useHelpOpener:()=>vi.fn()}));
vi.mock('@/features/help/Hint',()=>({Hint:()=>null}));
vi.mock('@tanstack/react-router',async (loadOriginal) => ({ ...await loadOriginal<object>(),useNavigate:()=>vi.fn(),Link:({children}:{children:ReactNode})=><a href="#enrolled">{children}</a>}));
vi.mock('@/features/resources/HomePicker',()=>({useHomeChoices:()=>({choices:[{id:'org',label:'Acme'}]}),HomePicker:({value,onChange}:Pick<HomePickerProps,'value'|'onChange'>)=><select aria-label="Home" value={value} onChange={(event)=>onChange(event.target.value)}><option value="">Personal</option><option value="org">Acme</option></select>}));
vi.mock('@/api/resources',async(load)=>({...await load<typeof ResourcesApi>(),
  createMachineToken:vi.fn(),createHostToken:vi.fn(),
  machineEnrollmentInfoQuery:{queryKey:['enrollment-info-test'],queryFn:()=>Promise.resolve({...info})},
  machinesQuery:{queryKey:['enrollment-machines-test'],queryFn:():Promise<Machine[]>=>Promise.resolve([])},
  hostsQuery:()=>({queryKey:['enrollment-hosts-test'],queryFn:():Promise<Host[]>=>Promise.resolve([])}),
}));
function reply(command:string):EnrollmentToken {return {token:'oenr_component.pin',expires_at:new Date(Date.now()+600_000).toISOString(),commands:{linux:command,macos:command,windows:command}};}
function connector(body:MachineEnrollmentTokenCreateBody):EnrollmentToken {
  return reply(`install.sh --roles '${body.roles?.join(',') ?? ''}' --delegate '${body.delegate?.join(',') ?? ''}'${body.dedicated===true?' --dedicated':''}`);
}
/** The dialog's first screen holds what a first day needs; the rest is under Options. */
async function showAdd() {
  const view=show(<AddMachineDialog onClose={vi.fn()}/>);
  await userEvent.click(await screen.findByRole('button',{name:i18n.t('start.options.title')}));
  return view;
}
async function showEntry(entry:'machine'|'host') {
  if(entry==='machine')return showAdd();
  return show(<AddHostDialog onClose={vi.fn()}/>);
}
async function showCommand() {const button=screen.getByRole('button',{name:i18n.t('machineInstallation.showCommand')});await waitFor(()=>expect(button).toBeEnabled());await userEvent.click(button);}
/** The field's accessible name includes its visible optional marker in both languages. */
function instanceName(name:string):boolean {
  return name.replace(/\s/gu,'')===(i18n.t('machineInstallation.instance')+i18n.t('ui.field.optional')).replace(/\s/gu,'');
}
beforeEach(()=>{
  vi.clearAllMocks();info.secure=true;info.public_url='https://orch.example';info.configure=undefined;
  vi.mocked(createMachineToken).mockImplementation((_key,body={})=>Promise.resolve(connector(body)));
  vi.mocked(createHostToken).mockImplementation((body)=>Promise.resolve(reply(`install-node.sh${body.delegate_policy===true?' --delegate-policy':''}`)));
});

for(const locale of ['en','zh-CN'] as const) it(`names roles once and mints only on Show command (${locale})`,async()=>{
  await setLocale(locale);
  try {
    const user=userEvent.setup();await showAdd();
    const help=i18n.t('taskGuides.open',{title:i18n.t('taskGuides.connectMachine')});
    expect(screen.getAllByRole('button',{name:help})).toHaveLength(1);
    await user.click(screen.getByRole('button',{name:help}));
    expect(createMachineToken).not.toHaveBeenCalled();expect(createHostToken).not.toHaveBeenCalled();
    for(const role of ['environment','agent','provider','node'] as const) {
      expect(screen.getAllByRole('checkbox',{name:i18n.t(`machines.add.roleChoices.${role}.name`)})).toHaveLength(1);
      expect(screen.getByText(i18n.t(`machines.add.roleChoices.${role}.description`))).toBeVisible();
    }
    expect(screen.getByText(locale==='en'?'Work in directories on Linux':'在 Linux 的目录中工作')).toBeVisible();
    await waitFor(()=>expect(screen.getByRole('button',{name:i18n.t('machineInstallation.showCommand')})).toBeEnabled());
    expect(screen.getByRole('button',{name:i18n.t('machineInstallation.showCommand')}).querySelector('[data-action-icon="show"].lucide-eye')).toBeInTheDocument();
    expect(createMachineToken).not.toHaveBeenCalled();expect(createHostToken).not.toHaveBeenCalled();
    expect(createMachineToken).not.toHaveBeenCalled();
    await showCommand();
    expect(await screen.findByText("install.sh --roles 'environment,agent,provider' --delegate '' --gateway automatic --folder '~/orch' --programs found --tool-access keep")).toBeVisible();
    expect(createMachineToken).toHaveBeenCalledTimes(1);
    await user.type(screen.getByRole('textbox',{name:instanceName}),'work');
    expect(screen.getByText(/install.sh.*--data-dir/u)).toHaveTextContent('/instances/work');
    expect(createMachineToken).toHaveBeenCalledTimes(1);
  }finally{await setLocale('en');}
});

for (const locale of ['en', 'zh-CN'] as const) for (const entry of ['machine', 'host'] as const) {
  it(`keeps the ${entry} act named by its entrance when Node changes (${locale})`, async () => {
    await setLocale(locale);
    const user = userEvent.setup();
    const view = await showEntry(entry);
    try {
      const name = i18n.t(entry === 'host' ? 'hosts.list.add' : 'machines.list.add');
      const other = i18n.t(entry === 'host' ? 'machines.list.add' : 'hosts.list.add');
      const dialog = screen.getByRole('dialog', { name });
      expect(within(dialog).getAllByRole('heading', { name })).toHaveLength(1);
      const node = within(dialog).getByRole('checkbox', { name: i18n.t('machines.add.roleChoices.node.name') });
      if (entry === 'host') expect(node).toBeChecked(); else expect(node).not.toBeChecked();
      await user.click(node);
      expect(dialog).toHaveAccessibleName(name);
      expect(screen.queryByRole('dialog', { name: other })).not.toBeInTheDocument();
      if (entry === 'host') expect(within(dialog).getByRole('textbox', { name: instanceName })).toBeVisible();
      else expect(within(dialog).queryByRole('textbox', { name: instanceName })).not.toBeInTheDocument();
      expect(createMachineToken).not.toHaveBeenCalled();
      expect(createHostToken).not.toHaveBeenCalled();
      await user.click(node);
      expect(dialog).toHaveAccessibleName(name);
      if (entry === 'host') expect(node).toBeChecked(); else expect(node).not.toBeChecked();
      expect(createMachineToken).not.toHaveBeenCalled();
      expect(createHostToken).not.toHaveBeenCalled();
    } finally { view.unmount(); await setLocale('en'); }
  });
}

it('hands over only selected roles and hides an old command until explicitly issuing new consent',async()=>{
  const user=userEvent.setup();await showAdd();await showCommand();
  await screen.findByText("install.sh --roles 'environment,agent,provider' --delegate '' --gateway automatic --folder '~/orch' --programs found --tool-access keep");
  await user.click(screen.getByRole('checkbox',{name:'Agent'}));
  await user.click(within(screen.getByRole('group',{name:'Environment'})).getByRole('switch'));
  await user.click(screen.getByRole('switch',{name:'Full control'}));
  expect(screen.queryByRole('button',{name:'Copy the command'})).not.toBeInTheDocument();
  expect(createMachineToken).toHaveBeenCalledTimes(1);
  await showCommand();
  expect(await screen.findByText("install.sh --roles 'environment,provider' --delegate 'environment' --dedicated --gateway automatic --folder '~/orch'")).toBeVisible();
  expect(createMachineToken).toHaveBeenLastCalledWith(expect.any(String),{roles:['environment','provider'],delegate:['environment'],dedicated:true});
});

it('offers Node alone with its root/system paths and mints on the host route after a home is chosen',async()=>{
  const user=userEvent.setup();await showAdd();
  await user.click(screen.getByRole('checkbox',{name:'Node'}));
  expect(screen.getByText(/\/usr\/local\/bin/u)).toHaveTextContent('/var/lib/orch-node');
  expect(screen.getByText(/\/usr\/local\/bin/u)).toHaveTextContent('/etc/orch');
  expect(screen.queryByRole('textbox',{name:instanceName})).not.toBeInTheDocument();
  for(const role of ['Environment','Agent','Provider']) expect(screen.getByRole('checkbox',{name:role})).not.toBeChecked();
  await user.selectOptions(screen.getByRole('combobox',{name:'Home'}),'org');
  expect(createHostToken).not.toHaveBeenCalled();await showCommand();
  expect(await screen.findByText('install-node.sh --gateway automatic')).toBeVisible();
  expect(createHostToken).toHaveBeenLastCalledWith({home_id:'org',access:'defaults',delegate_policy:false},expect.any(String));
  expect(createMachineToken).not.toHaveBeenCalled();
});

it('never mints or prints an installer command for a nonloopback HTTP system',async()=>{
  info.secure=false;info.public_url='http://orch.example';
  await showAdd();
  expect(await screen.findByText('Configure public_url before enrolling a machine')).toBeVisible();
  expect(screen.getByRole('button',{name:'Show command'})).toBeDisabled();
  expect(createMachineToken).not.toHaveBeenCalled();expect(createHostToken).not.toHaveBeenCalled();
  expect(screen.queryByRole('button',{name:'Copy the command'})).not.toBeInTheDocument();
});

it('never displays a late token for a different home and requires another explicit request',async()=>{
  let finish:(token:EnrollmentToken)=>void=()=>{throw new Error('not requested');};
  const pending=new Promise<EnrollmentToken>((resolve)=>{finish=resolve;});
  vi.mocked(createMachineToken).mockImplementationOnce(()=>pending);
  const user=userEvent.setup();await showAdd();await showCommand();
  await user.selectOptions(screen.getByRole('combobox',{name:'Home'}),'org');
  await act(async()=>{finish(reply('OLD COMMAND'));await pending;});
  expect(screen.queryByText('OLD COMMAND --gateway automatic')).not.toBeInTheDocument();expect(createMachineToken).toHaveBeenCalledTimes(1);
  await showCommand();await waitFor(()=>expect(createMachineToken).toHaveBeenCalledTimes(2));
  expect(createMachineToken).toHaveBeenLastCalledWith(expect.any(String),{home_id:'org',roles:['environment','agent','provider'],delegate:[],dedicated:false});
});

it('writes foreground and named-instance choices without changing token permissions',()=>{
  const token=reply('INSTALL');
  expect(commandFor(token,'linux',{foreground:true,instance:'work',node:false})).toBe('INSTALL --no-service --data-dir "${XDG_DATA_HOME:-$HOME/.local/share}/orch-connector/instances/work" && "$HOME/.local/bin/orch-connector" --data-dir "${XDG_DATA_HOME:-$HOME/.local/share}/orch-connector/instances/work" run');
  expect(commandFor(token,'windows',{foreground:true,instance:'work',node:false})).toContain("-NoService -DataDir (Join-Path $env:LOCALAPPDATA 'Orch/connector/instances/work')");
  expect(commandFor(token,'linux',{foreground:true,instance:'ignored',node:true})).toBe('INSTALL --no-service && /usr/local/bin/orch-node --config /etc/orch/orch.toml run');
});

it('honors loopback HTTP installer eligibility while retaining explicit Show command',async()=>{
  info.secure=true;info.public_url='http://127.0.0.1:3000';
  await showAdd();
  await waitFor(()=>expect(screen.getByRole('button',{name:'Show command'})).toBeEnabled());
  expect(createMachineToken).not.toHaveBeenCalled();expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  await showCommand();expect(await screen.findByText("install.sh --roles 'environment,agent,provider' --delegate '' --gateway automatic --folder '~/orch' --programs found --tool-access keep")).toBeVisible();
  expect(createMachineToken).toHaveBeenCalledTimes(1);
});


for (const locale of ['en','zh-CN'] as const) for (const entry of ['machine','host'] as const) for (const setting of ['public_url','[[gateway.endpoints]]']) {
  it(`withholds every ${entry} command and token until ${setting} is configured (${locale})`, async()=> {
    await setLocale(locale);
    info.secure=false; info.configure=setting;
    const view=await showEntry(entry);
    try {
      expect(await screen.findByText(i18n.t('machineInstallation.configureAddress',{setting}))).toBeVisible();
      expect(screen.queryByRole('button',{name:i18n.t('machines.add.copy')})).not.toBeInTheDocument();
      expect(screen.getByRole('button',{name:i18n.t('machineInstallation.showCommand')})).toBeDisabled();
      expect(createMachineToken).not.toHaveBeenCalled(); expect(createHostToken).not.toHaveBeenCalled();
    } finally {view.unmount();await setLocale('en');}
  });
}

for(const locale of ['en','zh-CN'] as const) for(const entry of ['machine','host'] as const) {
  it(`explains the expired ${entry} token without exposing its command (${locale})`,async()=>{
    await setLocale(locale);
    const expired={...reply('EXPIRED INSTALLER COMMAND'),expires_at:'2000-01-01T00:00:00Z'};
    if(entry==='host')vi.mocked(createHostToken).mockResolvedValueOnce(expired);
    else vi.mocked(createMachineToken).mockResolvedValueOnce(expired);
    const view=await showEntry(entry);
    try {
      if(entry==='host')await userEvent.selectOptions(screen.getByRole('combobox',{name:'Home'}),'org');
      await showCommand();
      expect(await screen.findByText(i18n.t('machines.add.expired'))).toBeVisible();
      expect(screen.queryByText('EXPIRED INSTALLER COMMAND')).not.toBeInTheDocument();
      expect(screen.queryByRole('button',{name:i18n.t('machines.add.copy')})).not.toBeInTheDocument();
      expect(screen.getByRole('button',{name:i18n.t('machineInstallation.showCommand')})).toBeEnabled();
    }finally{view.unmount();await setLocale('en');}
  });
}

it('changes the gateway flag of the displayed installer without minting another consent token', async () => {
  await showAdd();
  await showCommand();
  expect(await screen.findByText("install.sh --roles 'environment,agent,provider' --delegate '' --gateway automatic --folder '~/orch' --programs found --tool-access keep")).toBeVisible();
  await userEvent.click(screen.getByRole('combobox', { name: i18n.t('regionalGateways.gateway') }));
  await userEvent.click(screen.getByRole('option', { name: 'Asia tools' }));
  expect(await screen.findByText("install.sh --roles 'environment,agent,provider' --delegate '' --gateway asia --folder '~/orch' --programs found --tool-access keep")).toBeVisible();
  expect(createMachineToken).toHaveBeenCalledTimes(1);
  expect(createMachineToken).toHaveBeenLastCalledWith(expect.any(String), { roles: ['environment', 'agent', 'provider'], delegate: [], dedicated: false });
  expect(createHostToken).not.toHaveBeenCalled();
});

for(const locale of ['en','zh-CN'] as const) it(`offers the folder, the agent programs found and the provider role by default, with no separate purpose (${locale})`,async()=>{
  await setLocale(locale);
  try {
    const user=userEvent.setup();await showAdd();
    expect(screen.queryByRole('combobox',{name:i18n.t('machineSignup.purpose')})).toBeNull();
    for(const role of ['environment','agent','provider'] as const)expect(screen.getByRole('checkbox',{name:i18n.t(`machines.add.roleChoices.${role}.name`)})).toBeChecked();
    const programs=screen.getByRole('switch',{name:i18n.t('machines.add.programs')});
    expect(programs).toBeChecked();
    expect(createMachineToken).not.toHaveBeenCalled();
    await showCommand();
    await waitFor(()=>expect(createMachineToken).toHaveBeenCalledWith(expect.any(String),expect.objectContaining({roles:['environment','agent','provider'],delegate:[]})));
    expect(await screen.findByText("install.sh --roles 'environment,agent,provider' --delegate '' --gateway automatic --folder '~/orch' --programs found --tool-access keep")).toBeVisible();
    // The choice is the installer's option, not the machine's consent: no other token is made for it.
    await user.click(programs);
    expect(await screen.findByText("install.sh --roles 'environment,agent,provider' --delegate '' --gateway automatic --folder '~/orch'")).toBeVisible();
    expect(createMachineToken).toHaveBeenCalledTimes(1);
    // Without the agent role there are no programs to list.
    await user.click(screen.getByRole('checkbox',{name:i18n.t('machines.add.roleChoices.agent.name')}));
    expect(screen.queryByRole('switch',{name:i18n.t('machines.add.programs')})).toBeNull();
  } finally {await setLocale('en');}
});

for (const locale of ['en', 'zh-CN'] as const) for (const entry of ['machine', 'host'] as const) {
  it(`uses the chosen ${entry} name without issuing another permission token (${locale})`, async () => {
    await setLocale(locale);
    const user = userEvent.setup();
    const view = await showEntry(entry);
    try {
      if (entry === 'host') await user.selectOptions(screen.getByRole('combobox', { name: 'Home' }), 'org');
      const field = screen.getByRole('textbox', { name: (name) => name.startsWith(i18n.t('resources.edit.name')) });
      expect(field).toHaveValue('');
      await showCommand();
      const before = vi.mocked(entry === 'host' ? createHostToken : createMachineToken).mock.calls.length;
      await user.type(field, "Team's $work");
      expect(screen.getByText(/--name/u)).toHaveTextContent("--name 'Team'\\''s $work'");
      expect(vi.mocked(entry === 'host' ? createHostToken : createMachineToken).mock.calls).toHaveLength(before);
      await user.clear(field);
      expect(screen.queryByText(/--name/u)).not.toBeInTheDocument();
    } finally { view.unmount(); await setLocale('en'); }
  });
}

for (const os of ['linux', 'macos', 'windows'] as const) {
  it(`keeps spaces, quotes and shell expressions inside the ${os} machine name`, () => {
    const options = { foreground: false, instance: '', node: false, name: "Team's $HOME $(whoami) `id`" };
    const command = commandFor(reply('INSTALL'), os, options);
    expect(command).toBe(os === 'windows'
      ? "INSTALL -Name 'Team''s $HOME $(whoami) `id`'"
      : "INSTALL --name 'Team'\\''s $HOME $(whoami) `id`'");
    expect(commandFor(reply('INSTALL'), os, { ...options, name: '   ' })).toBe('INSTALL');
  });
}

for (const quote of ['\u2018', '\u2019', '\u201a', '\u201b']) {
  it(`keeps the PowerShell quote U+${quote.codePointAt(0)?.toString(16)} literal in a name and gateway`, () => {
    const value = `Team${quote}$HOME $(exit 99)`;
    const literal = `'Team${quote}${quote}$HOME $(exit 99)'`;
    expect(commandFor(reply('INSTALL'), 'windows', { foreground: false, instance: '', node: false, name: value, gateway: value }))
      .toBe(`INSTALL -Gateway ${literal} -Name ${literal}`);
    expect(commandFor(reply('INSTALL'), 'linux', { foreground: false, instance: '', node: false, name: value, gateway: value }))
      .toBe(`INSTALL --gateway '${value}' --name '${value}'`);
  });
}

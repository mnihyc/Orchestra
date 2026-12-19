/** The source's actual proposals become saved models and native readiness in the same act. */
import { MODEL_ESTIMATE } from '../doubles/fixtures';
import { QueryClient,QueryClientProvider,useQuery } from '@tanstack/react-query';
import type { ReactElement } from 'react';
import { act,cleanup,screen,waitFor,within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach,beforeEach,expect,it,vi } from 'vitest';
import type * as Resources from '@/api/resources';
import { acceptSuggestions,createModel,updateModel,providerKey } from '@/api/resources';
import { answerChanges } from '@/api/actAnswers';
import { applyChanges } from '@/api/acts';
import { AddModelDialog, ModelEditorDialog } from '@/features/resources/providers/ModelEditor';
import { ProviderModels } from '@/features/resources/providers/Models';
import { ProviderSetupNotice } from '@/features/resources/providers/SetupNotice';
import type { ProviderModelPage,ModelParameters,ModelSuggestion,Provider,ProviderModel,ProviderModelSuggestionAcceptReply,ProviderModelAdded } from '@/generated/api-types';
import { i18n,setLocale } from '@/i18n';
import { formatNumber } from '@/lib/format';
import { listUpstreamModels,planProvider,SOURCE_DESCRIPTOR } from '../unit/provider-plan-fixtures';
import { show, skipOverflowFallback } from './support';

// These cases prove source and form behavior; layout fallback has its own component cases.

skipOverflowFallback();
const pages = vi.hoisted(() => ({ models: vi.fn<(q: string, cursor: string | null) => Promise<ProviderModelPage>>() }));
const catalogueRead = vi.hoisted(() => vi.fn<() => Promise<ModelSuggestion[]>>());
const defaults = vi.hoisted(() => ({ read: vi.fn<(name: string) => Promise<ModelParameters>>() }));
vi.mock('@/features/resources/providers/Caps', () => ({ ModelLimits: () => null }));
vi.mock('@/api/resources',async(load)=>{
  const actual = await load<typeof Resources>();
  return {...actual,acceptSuggestions:vi.fn(),createModel:vi.fn(),updateModel:vi.fn(),
  providerModelsPageQuery: (id: string, q: string) => ({ queryKey: ['provider-model-pages', id, q], initialPageParam: null as string | null,
    queryFn: ({ pageParam }: { pageParam: string | null }) => pages.models(q, pageParam), getNextPageParam: (page: ProviderModelPage) => page.next_cursor, staleTime: Infinity }),
    providerModelDefaultsQuery:(id:string,name:string)=>({queryKey:['provider-model-defaults',id,name],queryFn:()=>defaults.read(name),retry:false}),
    providerFactsModelsQuery:(id:string,at:string|null)=>({...actual.providerFactsModelsQuery(id,at),queryFn:catalogueRead})};
});
async function enter(user:ReturnType<typeof userEvent.setup>,field:HTMLElement,value:string) {
  await user.click(field);
  await user.paste(value);
}
const read=vi.fn<()=>Promise<Provider>>();
function Page({initial}:{initial:Provider}) {
  const query=useQuery({queryKey:providerKey(initial.id),queryFn:read,initialData:initial,staleTime:Infinity});
  return <><ProviderSetupNotice provider={query.data} manage currentTab="models" onTab={vi.fn()}/><ProviderModels provider={query.data} manage/></>;
}
const LISTED:ModelSuggestion[]=[{model_name:'gpu-small',display_name:'GPU Small',listed:true,parameters:{context_window:32768}},
  {model_name:'gpu-large',display_name:'GPU Large',listed:true,parameters:{context_window:131072}}];
beforeEach(() => { catalogueRead.mockReset().mockResolvedValue(LISTED); });
function sourceProvider():Provider {
  const provider=planProvider({kind:'api',status:'needs_setup',status_detail:'it needs an enabled model',models:[],
    upstreams:[{protocol:'openai-chat',base_url:'https://gpu.example/v1',options:{auth:'none'}}]});
  provider.sources.models={...provider.sources.models,by:'program',name:'gpu-box',descriptor:{...SOURCE_DESCRIPTOR,name:'gpu-box',title:'GPU box'}};
  provider.facts_state.models='told';
  provider.facts.models_count=LISTED.length;
  return provider;
}
beforeEach(() => { defaults.read.mockImplementation((name) => Promise.resolve(LISTED.find((model) => model.model_name === name)?.parameters ?? {})); });
afterEach(async()=>{cleanup();vi.clearAllMocks();vi.restoreAllMocks();delete document.documentElement.dataset.theme;await setLocale('en');});
function showEditor(node: ReactElement, provider: Provider, models: ModelSuggestion[] = LISTED) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  listUpstreamModels(client, provider, models);
  return show(node, client);
}


it.each(['en', 'zh-CN'] as const)('shows a viewer the pending catalogue and retries its failed read (%s)', async (locale) => {
  await setLocale(locale);
  const provider = sourceProvider();
  provider.access.permissions = ['provider.view'];
  let refuse: ((error: Error) => void) | undefined;
  const pending = new Promise<ModelSuggestion[]>((_resolve, reject) => { refuse = reject; });
  catalogueRead.mockReturnValueOnce(pending);
  const cache = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const view = show(<ProviderModels provider={provider} manage={false} />, cache);
  try {
    await waitFor(() => expect(catalogueRead).toHaveBeenCalledOnce());
    expect(screen.getByRole('status')).toHaveAttribute('aria-busy', 'true');
    const fail = refuse;
    if (fail === undefined) throw new Error('The deferred catalogue reader is required');
    await act(async () => { fail(new Error('The stored catalogue is unavailable')); await pending.catch(() => undefined); });
    const error = await screen.findByRole('alert');
    await userEvent.click(within(error).getByRole('button', { name: i18n.t('common.tryAgain') }));
    await waitFor(() => expect(catalogueRead).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(screen.queryByRole('alert')).not.toBeInTheDocument());
    expect(screen.queryByRole('button', { name: i18n.t('providers.models.addAll') })).not.toBeInTheDocument();
  } finally { view.unmount(); cache.clear(); }
});

for(const locale of ['en','zh-CN'] as const)for(const theme of ['light','dark'])it(`accepts GPU Small and GPU Large without a false setup error or another read (${locale}, ${theme})`,async()=>{
  await setLocale(locale);document.documentElement.dataset.theme=theme;
  const initial=sourceProvider();const client=new QueryClient({defaultOptions:{queries:{retry:false},mutations:{retry:false}}});
  const added:ProviderModel[]=LISTED.map((proposal)=>({...MODEL_ESTIMATE,id:proposal.model_name,model_name:proposal.model_name,
    display_name:proposal.display_name,parameters:proposal.parameters,groups:[],enabled:true,source:'suggested'}));
  const ready={...initial,status:'ready' as const,status_detail:null,models:added};
  const reply:ProviderModelSuggestionAcceptReply={added:added.map((model)=>({id:model.id,model_name:model.model_name,display_name:model.display_name,enabled:model.enabled})),provider:ready};
  let finish:(()=>Promise<void>)|undefined;
  vi.mocked(acceptSuggestions).mockImplementation((id,names)=>new Promise<ProviderModelAdded[]>((resolve)=>{
    finish=async()=>{
      await applyChanges(answerChanges({method:'POST',path:'/providers/{id}/models/suggestions/accept',input:{model_names:names},answer:reply},
        (part)=>part==='id'?id:'',[{key:['provider'],id}]),client);
      resolve(reply.added);
    };
  }));
  listUpstreamModels(client,initial,LISTED);
  const user=userEvent.setup();show(<QueryClientProvider client={client}><Page initial={initial}/></QueryClientProvider>);
  expect(await screen.findByText('GPU Small',{exact:true})).toBeVisible();expect(screen.getByText('GPU Large',{exact:true})).toBeVisible();
  expect(screen.queryByText(i18n.t('providers.phrase.needsModel'))).not.toBeInTheDocument();
  await user.click(screen.getByRole('button',{name:i18n.t('providers.models.addAll')}));
  expect(acceptSuggestions).toHaveBeenCalledExactlyOnceWith(initial.id,['gpu-small','gpu-large']);
  expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  // While the request is out the button that was pressed shows the wait; the other one only stands still.
  expect(screen.getByRole('button',{name:i18n.t('providers.models.addAll')})).toHaveAttribute('aria-busy','true');
  const selected=screen.getByRole('button',{name:i18n.t('providers.models.addSelected')});
  expect(selected).not.toHaveAttribute('aria-busy');expect(selected).toBeDisabled();
  const acknowledge=finish;if(acknowledge===undefined)throw new Error('model acceptance was not issued');
  await act(async()=>{await acknowledge();});
  await waitFor(()=>expect(screen.queryByRole('button',{name:i18n.t('providers.models.addAll')})).not.toBeInTheDocument());
  for(const name of ['GPU Small','GPU Large'])expect(screen.getByRole('switch',{name:i18n.t('providers.models.enabledLabel',{name})})).toBeChecked();
  expect(client.getQueryData(providerKey(initial.id))).toEqual(ready);
  expect(screen.queryByText(i18n.t('providers.phrase.needsModel'))).not.toBeInTheDocument();expect(read).not.toHaveBeenCalled();
});

it('keeps an actual models-source failure visible on its recovery panel',()=>{
  const provider=sourceProvider();provider.sources.models.last_error={code:'unavailable',message:'GPU box could not be read',at:'2026-10-16T00:00:00Z'};
  const client=new QueryClient({defaultOptions:{queries:{retry:false},mutations:{retry:false}}});
  listUpstreamModels(client,provider,LISTED);
  show(<Page initial={provider}/>,client);
  expect(screen.getByRole('alert')).toBeVisible();
  expect(screen.queryByText(i18n.t('providers.phrase.needsModel'))).not.toBeInTheDocument();
});

it('says that adding switches on what a model offers, and offers the suggestions as what they offer', async () => {
  const provider=sourceProvider();
  const client=new QueryClient({defaultOptions:{queries:{retry:false},mutations:{retry:false}}});
  listUpstreamModels(client,provider,[{model_name:'gpu-small',display_name:'GPU Small',listed:true,parameters:{context_window:32768,offered:{service_tiers:[{id:'fast',label:'Fast'}]}}}]);
  show(<Page initial={provider}/>,client);
  expect(await screen.findByText(i18n.t('models.list.suggestionsOffer'))).toBeVisible();
  expect(screen.getByText(i18n.t('models.list.offers',{list:'Fast'}))).toBeVisible();
  expect(screen.queryByText(/Offered, not switched on/)).not.toBeInTheDocument();
});

it('shows what an added model has switched on in its row, with nothing left offered', () => {
  const provider=sourceProvider();
  const model:ProviderModel={...MODEL_ESTIMATE,id:'gpu-small',model_name:'gpu-small',display_name:'GPU Small',groups:[],enabled:true,source:'suggested',
    parameters:{context_window:272000,context_max:1000000,default_context:272000,service_tiers:[{id:'fast',label:'Fast'}],access_programs:['early'],efforts:['low','high'],
      offered:{context_max:1000000,service_tiers:[{id:'fast',label:'Fast'}],access_programs:['early']}}};
  show(<Page initial={{...provider,models:[model]}}/>);
  const row=screen.getAllByRole('row').find((one)=>one.textContent.includes('GPU Small'));
  if(row===undefined)throw new Error('The added model has a row');
  expect(row).toHaveTextContent('Fast');expect(row).toHaveTextContent('early');
  expect(row).not.toHaveTextContent('Offered, not switched on');
});

for(const locale of ['en','zh-CN'] as const)it(`keeps an unknown window optional and shows the catalogue fallback when one is known (${locale})`,async()=>{
  await setLocale(locale);
  const user=userEvent.setup();const provider=sourceProvider();const onClose=vi.fn();
  vi.mocked(createModel).mockResolvedValue({...MODEL_ESTIMATE,id:'gpu-small',model_name:'gpu-small',display_name:'GPU Small',groups:[],enabled:true,source:'manual',parameters:{}});
  const client=new QueryClient({defaultOptions:{queries:{retry:false},mutations:{retry:false}}});
  listUpstreamModels(client,provider,LISTED);
  const view=show(<AddModelDialog provider={provider} onClose={onClose}/>,client);
  const optional=i18n.t('ui.field.optional'),window=i18n.t('models.editor.context.window'),routing=screen.getByLabelText(i18n.t('providers.models.routingName'));
  expect(screen.getAllByRole('textbox')[0]).toBe(screen.getByLabelText(i18n.t('providers.models.displayName') + ' ' + optional));
  // An unknown window remains unknown; adding does not require a guessed fact.
  await user.click(routing);
  await user.paste('unlisted');
  expect(screen.getByLabelText(`${window} ${optional}`)).toBeInTheDocument();
  expect(screen.getByLabelText(`${i18n.t('providers.models.effortsLabel')} ${optional}`)).toHaveAttribute('placeholder',i18n.t('models.editor.none'));
  await user.click(screen.getByRole('button',{name:i18n.t('providers.models.addSubmit')}));
  await waitFor(()=>expect(createModel).toHaveBeenCalledExactlyOnceWith(provider.id,{model_name:'unlisted',parameters:{}}));
  view.unmount();vi.mocked(createModel).mockClear();
  showEditor(<AddModelDialog provider={provider} onClose={onClose}/>,provider);
  // A name the catalogue lists reports its window, which fills what is left empty.
  await user.click(screen.getByLabelText(i18n.t('providers.models.routingName')));
  await user.paste('gpu-small');
  const field=screen.getByLabelText(`${window} ${optional}`);
  await waitFor(() => expect(field).toHaveValue('32768'));
  expect(field).toHaveAttribute('placeholder',i18n.t('models.editor.fromCatalogue',{value:formatNumber(32768,locale)}));
  await user.click(screen.getByRole('button',{name:i18n.t('providers.models.addSubmit')}));
  await waitFor(()=>expect(createModel).toHaveBeenCalledExactlyOnceWith(provider.id,{model_name:'gpu-small',parameters:{context_window:32768}}));
  await waitFor(()=>expect(onClose).toHaveBeenCalled());
});

it('searches every model on the server and retains an unfinished name while paging through results', async () => {
  vi.spyOn(HTMLElement.prototype, 'offsetHeight', 'get').mockImplementation(function (this: HTMLElement) { return this.tagName === 'TR' ? 72 : 384; });
  vi.spyOn(HTMLElement.prototype, 'offsetWidth', 'get').mockReturnValue(600);
  const initial = sourceProvider();
  initial.models = Array.from({ length: 1_001 }, (_, index) => ({ ...MODEL_ESTIMATE, id: 'listed-' + String(index), model_name: 'model-' + String(index),
    display_name: 'Model ' + String(index).padStart(4, '0'), groups: [], enabled: true, source: 'manual' as const, parameters: {} }));
  pages.models.mockImplementation((q, cursor) => Promise.resolve({ items: q === '' ? cursor === null ? initial.models.slice(0, 37) : initial.models.slice(37, 74)
    : initial.models.filter((model) => model.display_name === q), next_cursor: q === '' && cursor === null ? 'next-models' : null }));
  const user = userEvent.setup(); show(<Page initial={initial} />);
  const first = await screen.findByRole('button', { name: i18n.t('providers.models.editName', { name: 'Model 0000' }) });
  expect(screen.queryByRole('button', { name: i18n.t('providers.models.editName', { name: 'Model 1000' }) })).toBeNull();
  await user.click(first);
  const name = screen.getByRole('textbox', { name: i18n.t('providers.models.displayName') });
  await user.clear(name); await user.paste('Unfinished model name');
  const search = screen.getByRole('searchbox', { name: i18n.t('providers.models.find') });
  await user.click(search); await user.paste('Model 1000');
  await screen.findByRole('button', { name: i18n.t('providers.models.editName', { name: 'Model 1000' }) });
  expect(pages.models).toHaveBeenCalledWith('Model 1000', null);
  await user.clear(search);
  expect(await screen.findByRole('textbox', { name: i18n.t('providers.models.displayName') })).toHaveValue('Unfinished model name');
});

for (const locale of ['en', 'zh-CN'] as const) it(`saves efforts and rates without inventing an unknown window (${locale})`, async () => {
  await setLocale(locale);
  const provider = sourceProvider();
  const model: ProviderModel = { ...MODEL_ESTIMATE, id: 'unknown', model_name: 'unknown', display_name: 'Unknown window', enabled: true, source: 'suggested', groups: [], parameters: {} };
  vi.mocked(updateModel).mockResolvedValue(model);
  const user = userEvent.setup();
  showEditor(<ModelEditorDialog provider={provider} model={model} onClose={vi.fn()} />,provider);
  await enter(user,screen.getByLabelText(new RegExp(`^${i18n.t('providers.models.effortsLabel')}`)), 'low, high');
  for (const key of ['rateInput', 'rateCached', 'rateOutput']) await enter(user,screen.getByRole('textbox', {name:new RegExp(`^${i18n.t(`providers.models.${key}`)}`)}), '1.25');
  await user.click(screen.getByRole('button', { name: i18n.t('providers.models.save') }));
  await waitFor(() => expect(updateModel).toHaveBeenCalledExactlyOnceWith(provider.id, model.id, { expected: { parameters: model.parameters, groups: model.groups }, groups: [], parameters: {
    efforts: ['low', 'high'], rate: { input_per_mtok: '1.25', cached_input_per_mtok: '1.25', output_per_mtok: '1.25' },
  } }));
});

it('uses the catalogue window for an inherited context start after clearing model facts', async () => {
  const provider = sourceProvider();
  const listed: ModelSuggestion[] = [{ model_name: 'gpu-small', display_name: 'GPU Small', listed: true,
    parameters: { context_window: 272000, efforts: ['low', 'high'], offered: { context_max: 1000000 } } }];
  const model: ProviderModel = { ...MODEL_ESTIMATE, id: 'small', model_name: 'gpu-small', display_name: 'GPU Small', enabled: true, source: 'manual', groups: [],
    parameters: { context_window: 400000, context_max: 1000000, default_context: 400000, efforts: ['low'], offered: { context_max: 1000000 } } };
  vi.mocked(updateModel).mockResolvedValue(model);
  const user = userEvent.setup();
  showEditor(<ModelEditorDialog provider={provider} model={model} onClose={vi.fn()} />,provider,listed);
  const window = screen.getByLabelText(new RegExp(`^${i18n.t('models.editor.context.window')}`));
  await user.clear(window);
  await user.clear(screen.getByLabelText(new RegExp(`^${i18n.t('providers.models.effortsLabel')}`)));
  expect(window).toHaveAttribute('placeholder', i18n.t('models.editor.fromCatalogue', { value: formatNumber(272000, 'en') }));
  await user.click(screen.getByRole('button', { name: i18n.t('providers.models.save') }));
  await waitFor(() => expect(updateModel).toHaveBeenCalledExactlyOnceWith(provider.id, model.id, { expected: { parameters: model.parameters, groups: model.groups }, groups: [], parameters: {
    context_max: 1000000, default_context: 272000, offered: { context_max: 1000000 },
  } }));
});

for (const locale of ['en', 'zh-CN'] as const) it(`fills the selected model defaults without overwriting edits and saves cleared options as off (${locale})`, async () => {
  await setLocale(locale);
  const provider = sourceProvider();
  let complete: ((value: ModelParameters) => void) | undefined;
  defaults.read.mockImplementation(() => new Promise<ModelParameters>((resolve) => { complete = resolve; }));
  vi.mocked(createModel).mockResolvedValue({ ...MODEL_ESTIMATE, id: 'created', model_name: 'gpu-small', display_name: 'GPU Small', parameters: {}, groups: [], enabled: true, source: 'manual' });
  showEditor(<AddModelDialog provider={provider} onClose={vi.fn()} />,provider);
  const user = userEvent.setup();
  await enter(user,screen.getByLabelText(i18n.t('providers.models.routingName')), 'gpu-small');
  const effort = screen.getByLabelText(new RegExp(`^${i18n.t('providers.models.effortsLabel')}`));
  await enter(user,effort, 'medium');
  await enter(user,screen.getByRole('textbox', {name:new RegExp(`^${i18n.t('providers.models.rateInput')}`)}), '3');
  const reply = complete; if (reply === undefined) throw new Error('The named default read starts');
  act(() => { reply({ context_window: 272000, context_max: 1000000, default_context: 272000, efforts: ['low', 'high'], default_effort: 'low', input_images: true, rate: { input_per_mtok: '1', cached_input_per_mtok: '0.2', output_per_mtok: '2' },
    service_tiers: [{ id: 'fast', label: 'Fast' }], access_programs: ['early'], offered: { service_tiers: [{ id: 'fast', label: 'Fast' }], access_programs: ['early'], context_max: 1000000 } }); });
  expect(effort).toHaveValue('medium');
  await waitFor(() => expect(screen.getByLabelText(new RegExp(`^${i18n.t('models.editor.context.window')}`))).toHaveValue('272000'));
  expect(screen.getByRole('textbox', {name:new RegExp(`^${i18n.t('providers.models.rateCached')}`)})).toHaveValue('0.2');
  expect(screen.getByRole('textbox', {name:new RegExp(`^${i18n.t('providers.models.rateOutput')}`)})).toHaveValue('2');
  const images = screen.getByRole('checkbox', { name: i18n.t('providers.models.imagesLabel') });
  expect(images).toBeChecked(); await user.click(images);
  await user.click(screen.getByRole('switch', { name: 'Fast' }));
  await user.click(screen.getByRole('switch', { name: 'early' }));
  await user.clear(screen.getByLabelText(new RegExp(`^${i18n.t('models.editor.context.largest')}`)));
  await user.click(screen.getByRole('button', { name: i18n.t('providers.models.addSubmit') }));
  await waitFor(() => expect(createModel).toHaveBeenCalledTimes(1));
  expect(vi.mocked(createModel).mock.calls[0]?.[1].parameters).toEqual({ efforts: ['medium'], input_images: false, context_window: 272000, rate: { input_per_mtok: '3', cached_input_per_mtok: '0.2', output_per_mtok: '2' },
    offered: { service_tiers: [{ id: 'fast', label: 'Fast' }], access_programs: ['early'], context_max: 1000000 } });
});

it.each(['en', 'zh-CN'] as const)('explains a failed first model listing before sending the manager to its recovery tab (%s)', async (locale) => {
  await setLocale(locale);
  const provider = sourceProvider();
  provider.facts_state.models = 'not_read_yet';
  provider.facts.models_count = null;
  provider.sources.models.last_error = { code: 'too_large', message: 'models', at: '2026-10-16T00:00:00Z' };
  show(<ProviderSetupNotice provider={provider} manage currentTab="overview" onTab={vi.fn()} />);
  expect(screen.getByText(i18n.t('providerSources.modelListingTooLarge'))).toBeVisible();
  expect(screen.getByRole('button', { name: i18n.t('resources.act.nextModels') })).toBeEnabled();
});

it('keeps the model definition reviewed at opening when a newer provider row arrives', async () => {
  const provider = sourceProvider();
  const model: ProviderModel = { ...MODEL_ESTIMATE, id: 'reviewed', model_name: 'reviewed', display_name: 'Reviewed model', enabled: true, source: 'manual', groups: [],
    parameters: { context_window: 272000, context_max: 1000000, access_programs: ['daybreakBlue'] } };
  vi.mocked(updateModel).mockResolvedValue(model);
  const view = showEditor(<ModelEditorDialog provider={provider} model={model} onClose={vi.fn()} />, provider);
  const current = { ...model, parameters: { context_window: 272000, context_max: 500000 } };
  view.rerender(<ModelEditorDialog provider={provider} model={current} onClose={vi.fn()} />);
  await userEvent.click(screen.getByRole('button', { name: i18n.t('providers.models.save') }));
  await waitFor(() => expect(updateModel).toHaveBeenCalledOnce());
  const request = vi.mocked(updateModel).mock.calls[0];
  expect(request?.slice(0, 2)).toEqual([provider.id, model.id]);
  expect(request?.[2].expected).toEqual({ parameters: model.parameters, groups: model.groups });
  expect(request?.[2].parameters?.access_programs).toEqual(['daybreakBlue']);
  expect(request?.[2].parameters?.context_max).toBe(1000000);
});

it('previews an unlisted embedding ID and saves the purpose the manager actually chooses', async () => {
  const provider = sourceProvider();
  const user = userEvent.setup();
  const saved: ProviderModel = { ...MODEL_ESTIMATE, id: 'local', model_name: 'text-embedding-3-small', display_name: '', groups: [], enabled: true, source: 'manual', parameters: {} };
  vi.mocked(createModel).mockResolvedValue(saved);
  showEditor(<AddModelDialog provider={provider} onClose={vi.fn()} />, provider);
  await user.type(screen.getByLabelText(i18n.t('providers.models.routingName')), saved.model_name);
  await user.click(screen.getByText(i18n.t('modelPicker.purpose'), { selector: 'summary' }));
  const embedding = await screen.findByRole('checkbox', { name: i18n.t('modelPicker.purposes.embedding') });
  expect(embedding).toBeChecked();
  expect(screen.queryByText(i18n.t('modelPicker.purposeUnknown'))).toBeNull();
  await user.click(screen.getByRole('switch', { name: i18n.t('modelPicker.overridePurpose') }));
  await user.click(embedding);
  await user.click(screen.getByRole('checkbox', { name: i18n.t('modelPicker.purposes.generation') }));
  await user.click(screen.getByRole('button', { name: i18n.t('providers.models.addSubmit') }));
  await waitFor(() => expect(createModel).toHaveBeenCalledTimes(1));
  const submitted = vi.mocked(createModel).mock.lastCall;
  expect(submitted?.[0]).toBe(provider.id);
  expect(submitted?.[1].model_name).toBe(saved.model_name);
  expect(submitted?.[1].parameters?.purposes).toEqual(['generation']);
});

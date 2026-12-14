/** Act answers and live rows replace loaded projections without refetching unrelated resources or any lists. */
import { InfiniteQueryObserver, QueryClient, QueryObserver } from '@tanstack/react-query';
import { describe, expect, it, vi } from 'vitest';
import { applyChanges, findAct, resourceChanges } from '@/api/acts';
import { applyRow, applyThread, cachedRow } from '@/api/cache';
import { resourceRows, type ResourceRows } from '@/api/listed';
import { LiveQueryClient, queryClient } from '@/api/query';
import { createApiClient, type Act } from '@/api/client';
import { targetSettingsKey } from '@/api/settings';
import { environmentSettingsKey } from '@/api/environments';
import { providerSettingsKey } from '@/api/resources';
import { jobQuery as forkJob } from '@/api/forks';
import { jobQuery as exportJob } from '@/api/exports';
import { retentionJobQuery } from '@/api/trace';
import { answerChanges } from '@/api/actAnswers';
import type { Environment, HiddenItem, Thread } from '@/generated/api-types';

const before = { id: 'p1', name: 'Team provider', status: 'active', home: { id: 'o1', name: 'Acme' }, access: { permissions: ['provider.view', 'provider.use'], administers: false }, revision: 1 };
const after = { ...before, name: 'Research provider', revision: 2 };

describe('answers replace rows', () => {
  it.each([
    { generation: 7, reportedGeneration: 7, registered: '/registered', reported: '/native', expected: '/native' },
    { generation: 8, reportedGeneration: 8, registered: '/new-registration', reported: '/new-native', expected: '/new-native' },
    { generation: 8, reportedGeneration: 7, registered: '/new-registration', reported: '/old-native', expected: '/new-registration' },
  ])('keeps a thread workspace current after a full environment view at generation $generation', ({ generation, reportedGeneration, registered, reported, expected }) => {
    const cache = new QueryClient();
    const key = ['thread-parameters', 'thread'];
    cache.setQueryData(key, { environment: { id: 'environment', workspace_root: '/native', registered_root: '/registered', generation: 7 } });
    applyRow(cache, { kind: 'environment', id: 'environment', value: {
      id: 'environment', workspace_root: registered, generation,
      facts: { workspace_root: reported, generation: reportedGeneration },
      access: { permissions: ['environment.view'] },
    } });
    expect(cache.getQueryData(key)).toEqual({ environment: {
      id: 'environment', workspace_root: expected, registered_root: registered, generation,
    } });
    cache.clear();
  });

  it('keeps unrelated tree projections intact and replaces only the changed path through a loaded page', async () => {
    // Projection identity must not depend on Query's optional deep structural sharing.
    const cache = new QueryClient({ defaultOptions: { queries: { structuralSharing: false } } });
    const alpha = { id: 'alpha', kind: 'topic', parent_id: 'project', name: 'Alpha' };
    const beta = { id: 'beta', kind: 'topic', parent_id: 'project', name: 'Beta' };
    const key = ['topics', 'project'];
    const original = { pages: [{ items: [alpha, beta], next_cursor: 'next' }], pageParams: [null] };
    cache.setQueryData(key, original, { updatedAt: 1 });
    try {
      await applyChanges([{ row: { kind: 'node', id: 'elsewhere', value: { id: 'elsewhere', kind: 'thread', name: 'Elsewhere' }, partial: true } }], cache);
      expect(cache.getQueryData(key)).toBe(original);
      expect(cache.getQueryState(key)?.dataUpdatedAt).toBe(1);
      await applyChanges([{ row: { kind: 'node', id: 'alpha', value: { ...alpha, name: 'Renamed' }, partial: true } }], cache);
      const updated = cache.getQueryData<typeof original>(key);
      expect(updated?.pages[0]?.items[0]?.name).toBe('Renamed');
      expect(updated?.pages[0]?.items[1]).toBe(beta);
      expect(updated?.pageParams).toBe(original.pageParams);
      expect(updated?.pages[0]?.next_cursor).toBe('next');
    } finally { cache.clear(); }
  });

  it('writes nothing where a row says nothing new, so that a read of the list on its way is not thrown away', async () => {
    const cache = new LiveQueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity } } });
    const key = ['shortcuts', 'project'];
    const kept = { id: 'kept', node_id: 'project', target: { kind: 'thread', id: 'thread' }, position: '1', state: 'deleted', item: null, last_name: 'Notes', org_id: null, view: null };
    const original = { pages: [{ items: [kept], next_cursor: null }], pageParams: [null] };
    cache.setQueryData(key, original);
    let answer: (page: unknown) => void = () => undefined;
    const observer = new InfiniteQueryObserver(cache, { queryKey: key, initialPageParam: null, getNextPageParam: () => null,
      queryFn: () => new Promise((resolve) => { answer = resolve; }) });
    const stop = observer.subscribe(() => undefined);
    try {
      const count = cache.getQueryState(key)?.dataUpdateCount;
      // The thread comes back (an Undo): its list of shortcuts is read again, and the thread's tree row arrives meanwhile,
      // with nothing that the shortcut holds of it changed.
      const reading = cache.refetchQueries({ queryKey: key, exact: true });
      await applyChanges([{ row: { kind: 'node', id: 'thread', value: { id: 'thread', kind: 'thread', name: 'Notes', parent_id: 'topic', tree_seq: 9 }, partial: true } }], cache);
      expect(cache.getQueryData(key)).toBe(original);
      expect(cache.getQueryState(key)?.dataUpdateCount).toBe(count);
      answer({ items: [{ ...kept, state: 'open', last_name: null, item: { name: 'Notes', path: [], org_id: 'org', archived: false, color: null } }], next_cursor: null });
      await reading;
      expect(cache.getQueryData<typeof original>(key)?.pages[0]?.items[0]?.state).toBe('open');
    } finally { stop(); cache.clear(); }
  });

  it.each(['before', 'after', 'overlap'] as const)('keeps renamed profile answers unique %s their live row', async (timing) => {
    const cache = new QueryClient();
    const old = { name: 'twitter', marker: 'old' }, live = { name: 'twitter-team', marker: 'live' };
    const accepted = { ...live, marker: 'accepted' }, other = { name: 'untouched' };
    const profiles = timing === 'before' ? [old] : timing === 'after' ? [live] : [old, live];
    const key = ['environment-browsers', 'one'];
    cache.setQueryData(key, { browsers: ['retained'], profiles: [...profiles, other] });
    cache.setQueryData(['environment-browsers', 'two'], { profiles: [old] });
    await applyChanges(findAct('PATCH', '/environments/one/browser-profiles/twitter', { answer: accepted })?.changes ?? [], cache);
    expect(cache.getQueryData(key)).toEqual({ browsers: ['retained'], profiles: [accepted, other] });
    expect(cache.getQueryData(['environment-browsers', 'two'])).toEqual({ profiles: [old] });
  });

  it('replaces the successful empty catalogue read with the upload answer without reloading usage',async()=>{
    const cache=new QueryClient();cache.setQueryData(['usage','catalogue',null],null);
    cache.setQueryData(['usage','report','me'],{turns:19});
    const read=vi.fn(()=>Promise.resolve(null));
    const observer=new QueryObserver(cache,{queryKey:['usage','catalogue',null],queryFn:read,staleTime:Infinity});
    const off=observer.subscribe(()=>undefined);
    const catalogue={format:1,as_of:'2026-10-15',unit:'USD',families:[]};
    try {
      const changes=findAct('POST','/admin/usage/catalogue',{answer:catalogue})?.changes??[];
      expect(changes).toEqual([{value:{key:['usage','catalogue',null],data:catalogue}},{rateViews:{nodeId:null}}]);
      await applyChanges(changes,cache);
      expect(cache.getQueryData(['usage','catalogue',null])).toEqual(catalogue);
      expect(cache.getQueryData(['usage','report','me'])).toEqual({turns:19});
      expect(read).not.toHaveBeenCalled();
    } finally {off();cache.clear();}
  });

  it('does not mistake a named nested program for the machine that returned it',async()=>{
    const cache=new QueryClient();cache.setQueryData(['machine','m1'],{id:'m1',name:'Workstation',platform_os:'linux'});
    const changes=answerChanges({method:'POST',path:'/machines/m1/programs',answer:{id:'program-1',name:'Local coder'}},()=> 'm1',[{key:['machine'],id:'m1'}]);
    expect(changes.filter((change)=>'row' in change && change.row.kind==='machine')).toEqual([]);
    await applyChanges(changes,cache);
    expect(cache.getQueryData(['machine','program-1'])).toBeUndefined();cache.clear();
  });

  it('Keep applies its returned lasting environment to the detail and loaded list without a refetch',async()=>{
    const access:Environment['access']={permissions:['environment.view','environment.manage'],administers:false,participating:true,admin_only:[],through:[]};
    const cache=new QueryClient();const source={id:'e1',name:'Disposable',revision:1,temporary:{expires_at:'2026-10-18T12:00:00Z'},config:{'env.lifetime':'temporary'},access};
    cache.setQueryData(['environment','e1'],source);cache.setQueryData(['environments',null],[source]);
    const kept={...source,revision:2,temporary:null,config:{'env.lifetime':'lasting'}};
    const refresh=vi.spyOn(cache,'invalidateQueries');
    const refetch=vi.spyOn(cache,'refetchQueries');
    const read=vi.spyOn(cache,'query');
    await applyChanges(findAct('POST','/environments/e1/keep',{answer:kept})?.changes ?? [],cache);
    expect(cache.getQueryData(['environment','e1'])).toEqual(kept);
    expect(cache.getQueryData(['environments',null])).toEqual([kept]);
    expect(refresh).not.toHaveBeenCalled();expect(refetch).not.toHaveBeenCalled();expect(read).not.toHaveBeenCalled();cache.clear();
  });

  it('workspace Export applies the job answer without replacing the environment with a job',async()=>{
    const cache=new QueryClient();const environment={id:'e1',name:'Disposable'};
    cache.setQueryData(['environment','e1'],environment);
    const job={id:'j1',kind:'snapshot',state:'running',progress:{percent:0},result:null,batch_id:null,environment_id:'e1'};
    const refresh=vi.spyOn(cache,'invalidateQueries');
    const refetch=vi.spyOn(cache,'refetchQueries');
    const read=vi.spyOn(cache,'query');
    await applyChanges(findAct('POST','/environments/e1/files/export',{answer:job})?.changes ?? [],cache);
    expect(cache.getQueryData(['job','j1'])).toEqual(job);
    expect(cache.getQueryData(['environment','e1'])).toEqual(environment);
    expect(refresh).not.toHaveBeenCalled();expect(refetch).not.toHaveBeenCalled();expect(read).not.toHaveBeenCalled();cache.clear();
  });
  it('updates a person wherever already named while keeping private Me fields out of public references',async()=>{
    const cache=new QueryClient();const person={id:'u1',display_name:'Ada',avatar:{text:'A',color:1}};
    cache.setQueryData(['shell-bootstrap','u1'],{person,state:{sidebar:{}}});
    cache.setQueryData(['provider','p1'],{...before,owner:person});
    cache.setQueryData(['user','u1'],{...person,description:'Public profile'});
    const me={...person,display_name:'Ada Research',avatar:{text:'AR',color:1},email:'private@example.test'};
    await applyChanges(findAct('PATCH','/me',{answer:me})?.changes ?? [],cache);
    expect(cache.getQueryData(['me'])).toEqual(me);
    expect(cache.getQueryData(['provider','p1'])).toMatchObject({owner:{display_name:'Ada Research',avatar:{text:'AR'}}});
    expect(JSON.stringify(cache.getQueryData(['provider','p1']))).not.toContain('private@example.test');
    expect(cache.getQueryData(['user','u1'])).toEqual({...person,display_name:'Ada Research',avatar:me.avatar,description:'Public profile'});
    cache.clear();
  });

  it('adds a returned token without caching its secret, and removes only that token on revoke', async()=>{
    const cache=new QueryClient();cache.setQueryData(['tokens'],[]);
    const info={id:'token-1',name:'Deploy',scopes:['thread.view'],node:null,created_at:'now',last_used_at:null,expires_at:null};
    await applyChanges(findAct('POST','/me/tokens',{answer:{token:'one-time secret',info,already_created:false}})?.changes ?? [],cache);
    expect(cache.getQueryData(['tokens'])).toEqual([info]);
    expect(JSON.stringify(cache.getQueryData(['tokens']))).not.toContain('one-time secret');
    await applyChanges(findAct('DELETE','/me/tokens/token-1')?.changes ?? [],cache);
    expect(cache.getQueryData(['tokens'])).toEqual([]);cache.clear();
  });

  it('applies a newly opened browser to its native list while preserving capabilities',async()=>{
    const cache=new QueryClient();const key=['environment-browsers','e1'];
    cache.setQueryData(key,{browsers:[],profiles:[{name:'Work'}],off:null,found:['chromium']});
    const browser={id:'browser-1',environment:{id:'e1'},profile:'Work',state:'open'};
    await applyChanges(findAct('POST','/environments/e1/browsers',{answer:browser})?.changes ?? [],cache);
    expect(cache.getQueryData(key)).toEqual({browsers:[browser],profiles:[{name:'Work'}],off:null,found:['chromium']});
    await applyChanges(findAct('DELETE','/browsers/browser-1',{answer:{...browser,state:'closed'}})?.changes ?? [],cache);
    expect(cache.getQueryData(key)).toMatchObject({browsers:[{id:'browser-1',state:'closed'}],profiles:[{name:'Work'}]});cache.clear();
  });

  it('replaces the detail, a chooser, every loaded cursor page and an embedded name, preserving their shapes', async () => {
    const cache = new QueryClient();
    const listKey = ['everything', 'u1', 'resources', { kinds: ['provider'], q: '', resource: { details: true } }];
    cache.setQueryData(['provider', 'p1'], before);
    cache.setQueryData(['providers', 'usable', null], [before]);
    cache.setQueryData(listKey, { pages: [{ items: [{ id: 'other', name: 'Elsewhere', resource: { kind: 'provider', value: { ...before, id: 'other' } } }], next_cursor: 'page-2' }, { items: [{ id: 'p1', name: before.name, resource: { kind: 'provider', value: before } }], next_cursor: null }], pageParams: [null, 'page-2'] });
    cache.setQueryData(['thread', 't1'], { binding: { provider: { id: 'p1', name: before.name } } });
    const reads = vi.spyOn(cache, 'invalidateQueries');
    await applyChanges(findAct('PATCH', '/providers/p1', { answer: { provider: after, job: null } })?.changes ?? [], cache);
    expect(cache.getQueryData(['provider', 'p1'])).toEqual(after);
    expect(cache.getQueryData(['providers', 'usable', null])).toEqual([after]);
    expect(cache.getQueryData(listKey)).toMatchObject({ pages: [{ next_cursor: 'page-2' }, { items: [{ name: after.name, resource: { value: after } }] }], pageParams: [null, 'page-2'] });
    expect(cache.getQueryData(['thread', 't1'])).toEqual({ binding: { provider: { id: 'p1', name: after.name } } });
    expect(reads).not.toHaveBeenCalled();
    cache.clear();
  });

  it('uses the native inventory projection for new policy fields, then replaces/removes matching rows in place', async () => {
    const cache = new QueryClient();
    const key = ['providers', 'u1', 'resources', { kinds: ['provider'], q: 'Research', resource: { details: true } }];
    cache.setQueryData(key, { pages: [{ items: [], next_cursor: null }], pageParams: [null] });
    let current=after;
    const read=vi.fn(()=>Promise.resolve({pages:[{items:[{id:'p1',name:current.name,my_access:'take_part',can_share:true,resource:{kind:'provider',value:current}}],next_cursor:null}],pageParams:[null]}));
    const observer=new QueryObserver(cache,{queryKey:key,queryFn:read,staleTime:Infinity});const off=observer.subscribe(()=>undefined);
    await applyChanges([{row:{kind:'provider',id:'p1',value:after,insert:true}}],cache);
    await applyChanges([{row:{kind:'provider',id:'p1',value:after,insert:true}}],cache);
    expect(read).toHaveBeenCalledTimes(1);
    expect(cache.getQueryData(key)).toMatchObject({ pages: [{ items: [{ id: 'p1', name: after.name,my_access:'take_part',can_share:true }] }] });
    applyRow(cache, { kind: 'provider', id: 'p1', value: { ...before, revision: 3 } });
    expect(cache.getQueryData(key)).toMatchObject({ pages: [{ items: [] }] });
    current={...after,revision:4};
    await applyChanges([{row:{kind:'provider',id:'p1',value:current,insert:true}}],cache);
    applyRow(cache, { kind: 'provider', id: 'p1', value: null });
    expect(cache.getQueryData(key)).toMatchObject({ pages: [{ items: [] }] });
    off();cache.clear();
  });

  it('replaces a full native DTO so removed config fields and newly supplied fields are accurate',()=>{
    const cache=new QueryClient();cache.setQueryData(['providers'],[{...before,config:{removed:true}}]);
    const row={...after,config:{added:true}};applyRow(cache,{kind:'provider',id:'p1',value:row});
    expect(cache.getQueryData(['providers'])).toEqual([row]);cache.clear();
  });

  it('does not invent rich detail from a minimal private name', () => {
    const cache = new QueryClient();
    cache.setQueryData(['everything'], [{ id: 'p1', name: 'Private', content_hidden: true }]);
    expect(cachedRow(cache, 'provider', 'p1')).toBeUndefined();
    cache.setQueryData(['providers'], [before]);
    expect(cachedRow(cache, 'provider', 'p1')).toEqual(before);
    cache.clear();
  });

  it('resolves initial data for missing, disabled and available details without enumerating 5,000 cached reads', () => {
    const cache = new LiveQueryClient();
    for (let i = 0; i < 5_000; i++) cache.setQueryData(['background', i], i);
    const list = ['environments', 'reader'];
    const row = { id: 'env', name: 'Workspace', access: { permissions: ['environment.view'] } };
    cache.setQueryData(list, [row]);
    const all = vi.spyOn(cache.getQueryCache(), 'getAll');
    try {
      for (let i = 0; i < 20; i++) {
        expect(cachedRow(cache, 'environment', '')).toBeUndefined();
        expect(cachedRow(cache, 'environment', 'missing')).toBeUndefined();
        expect(cachedRow(cache, 'environment', row.id)).toBe(row);
      }
      expect(all).not.toHaveBeenCalled();
      expect(cachedRow(cache, 'provider', row.id)).toBeUndefined();
      const second = ['everything', 'reader', 'resources'];
      cache.setQueryData(second, { pages: [{ items: [{ id: row.id, resource: { kind: 'environment', value: row } }] }] });
      cache.removeQueries({ queryKey: list, exact: true });
      expect(cachedRow(cache, 'environment', row.id)).toBe(row);
      cache.setQueryData(second, { pages: [{ items: [{ id: row.id, content_hidden: true }] }] });
      expect(cachedRow(cache, 'environment', row.id)).toBeUndefined();
    } finally { all.mockRestore(); cache.clear(); }
  });

  it('sees a list replacement or withdrawal while that list is notifying its detail readers', () => {
    const cache = new LiveQueryClient();
    const key = ['providers', 'mine'];
    cache.setQueryData(key, [before]);
    const names: (string | undefined)[] = [];
    const observer = new QueryObserver(cache, { queryKey: key, enabled: false });
    const off = observer.subscribe(() => names.push(cachedRow(cache, 'provider', before.id)?.name));
    try {
      cache.setQueryData(key, [after]);
      cache.setQueryData(key, []);
      expect(names).toEqual([after.name, undefined]);
    } finally { off(); cache.clear(); }
  });

  it('does not seed a provider page from a list row that holds none of its models', () => {
    const cache = new QueryClient();
    const row = { ...before, models_count: 2, models: [] };
    cache.setQueryData(['everything', 'u1', 'resources'], { pages: [{ items: [{ id: 'p1', kind: 'provider', resource: { kind: 'provider', value: row } }] }], pageParams: [null] });
    expect(cachedRow(cache, 'provider', 'p1')).toBeUndefined();
    const whole = { ...row, models: [{ id: 'm1' }, { id: 'm2' }] };
    cache.setQueryData(['providers'], [whole]);
    expect(cachedRow(cache, 'provider', 'p1')).toEqual(whole);
    cache.clear();
  });

  it('updates the table counts when a model or an environment thread changes', () => {
    const cache = new QueryClient();
    const providerKey = ['providers', 'reader', 'resources', { kinds: ['provider'], resource: { rows: true } }];
    const environmentKey = ['environments', 'reader', 'resources', { kinds: ['environment'], resource: { rows: true } }];
    const page = (kind: string, value: object) => ({ pages: [{ items: [{ id: 'p1', kind, resource_row: { kind, value } }] }], pageParams: [null] });
    cache.setQueryData(providerKey, page('provider', { ...before, list_row: true, enabled_models_count: 0 }));
    cache.setQueryData(environmentKey, page('environment', { ...before, list_row: true, threads_count: 0, topics_count: 0, start_allowed: true }));
    applyRow(cache, { kind: 'provider', id: 'p1', value: { ...after, models: [{ enabled: true }, { enabled: false }] } });
    applyRow(cache, { kind: 'environment', id: 'p1', value: { ...after, threads: [{ topic: { id: 'a' } }, { topic: { id: 'a' } }], network: { required_mode: 'restricted', mode: 'open' } } });
    const first = (key: readonly unknown[]) => cache.getQueryData<{ pages: { items: { resource_row: { value: unknown } }[] }[] }>(key)?.pages[0]?.items[0]?.resource_row.value;
    expect(first(providerKey)).toMatchObject({ enabled_models_count: 1 });
    expect(first(environmentKey)).toMatchObject({ threads_count: 2, topics_count: 1, start_allowed: false });
    cache.clear();
  });

  it('refreshes an embedded sharing summary after its home defaults change without reading unrelated lists', async () => {
    const cache = new QueryClient();
    const key = (kind: string) => [kind, 'reader', 'resources', { kinds: [kind], resource: { rows: true } }];
    const page = (home: string, permission: string) => ({ pages: [{ items: [{ id: home, sharing: { home_id: home, rows: [{ permission }] }, home_path: [] }] }], pageParams: [null] });
    const fresh = page('home-a', 'provider.manage');
    const read = vi.fn(() => Promise.resolve(fresh)), unrelated = vi.fn(() => Promise.resolve(page('home-b', 'host.view')));
    cache.setQueryData(key('providers'), page('home-a', 'provider.view'));
    cache.setQueryData(key('hosts'), page('home-b', 'host.view'));
    cache.setQueryData(key('agents'), page('home-a', 'agent.view'));
    const shown = new QueryObserver(cache, { queryKey: key('providers'), queryFn: read, staleTime: Infinity });
    const other = new QueryObserver(cache, { queryKey: key('hosts'), queryFn: unrelated, staleTime: Infinity });
    const off = shown.subscribe(() => undefined), offOther = other.subscribe(() => undefined);
    try {
      expect(read).not.toHaveBeenCalled();
      await applyChanges([{ key: ['defaults'], id: 'home-a' }], cache);
      expect(read).toHaveBeenCalledOnce();
      expect(unrelated).not.toHaveBeenCalled();
      expect(cache.getQueryData(key('providers'))).toEqual(fresh);
      expect(cache.getQueryData(key('agents'))).toBeUndefined();
    } finally { off(); offOther(); cache.clear(); }
  });

  it('keeps every table projection separate from a full resource page after a live update', () => {
    for (const kind of ['provider', 'agent', 'environment', 'host', 'machine', 'template', 'mcp_server', 'mount', 'skill'] as const) {
      const cache = new QueryClient();
      const key = ['everything', 'reader', 'resources', { kinds: [kind], resource: { rows: true } }];
      const row = { ...before, list_row: true };
      cache.setQueryData(key, { pages: [{ items: [{ id: 'p1', kind, resource_row: { kind, value: row } }] }], pageParams: [null] });
      expect(cachedRow(cache, kind, 'p1')).toBeUndefined();
      applyRow(cache, { kind, id: 'p1', value: { ...after, config: { onlyOnThePage: true } } });
      const held = cache.getQueryData<{ pages: { items: { resource_row: { value: typeof row } }[] }[] }>(key)?.pages[0]?.items[0]?.resource_row.value;
      expect(held).toMatchObject({ list_row: true, name: after.name });
      expect(held).not.toHaveProperty('config');
      cache.removeQueries({ queryKey: [kind === 'mcp_server' ? 'mcp-server' : kind, 'p1'], exact: true });
      expect(cachedRow(cache, kind, 'p1')).toBeUndefined();
      cache.clear();
    }
  });

  it('removes a withdrawn private name stored beside readable resource rows', () => {
    const cache = new QueryClient();
    const hidden: HiddenItem = { id: 'hidden-provider', kind: 'provider', name: 'Private', parent_id: null, owner: null, private: true, content_hidden: true };
    cache.setQueryData(['providers'], resourceRows<typeof before>([before, hidden]));
    try {
      applyRow(cache, { kind: 'provider', id: hidden.id, value: null });
      const rows = cache.getQueryData<ResourceRows<typeof before>>(['providers']);
      expect(rows).toHaveLength(1);
      expect(rows?.[0]).toEqual(before);
      expect(rows?.privateRows).toEqual([]);
    } finally { cache.clear(); }
  });

  it('keeps a known nested-home row when a rename does not carry its ancestor path',()=>{
    const cache=new QueryClient();const key=['providers','u1','resources',{kinds:['provider'],q:'',resource:{home:'root',details:true}}];
    const value={...before,home:{id:'department',name:'Research'}};
    cache.setQueryData(key,{pages:[{items:[{id:'p1',name:value.name,resource:{kind:'provider',value}}],next_cursor:null}],pageParams:[null]});
    applyRow(cache,{kind:'provider',id:'p1',value:{...value,name:'Renamed provider',revision:2}});
    expect(cache.getQueryData(key)).toMatchObject({pages:[{items:[{id:'p1',name:'Renamed provider'}]}]});
    cache.clear();
  });

  it('updates live references without rewriting captured model inputs or user JSON that happens to contain an id',()=>{
    const cache=new QueryClient();const captured={id:'p1',name:'Captured name'};
    cache.setQueryData(['model-inputs','t1'],{body:{provider:captured},raw:captured,config:{choice:captured},binding:{provider:{id:'p1',name:before.name}}});
    applyRow(cache,{kind:'provider',id:'p1',value:after});
    expect(cache.getQueryData(['model-inputs','t1'])).toEqual({body:{provider:captured},raw:captured,config:{choice:captured},binding:{provider:{id:'p1',name:after.name}}});
    cache.clear();
  });

  it('does not turn a tree summary into a pending detail’s full DTO',()=>{
    const cache=new QueryClient();
    const observer=new QueryObserver(cache,{queryKey:['node','project'],queryFn:()=>Promise.resolve({id:'project',name:'Full project',access:{permissions:['project.view']}}),enabled:false});
    const off=observer.subscribe(()=>undefined);
    applyRow(cache,{kind:'node',id:'project',value:{id:'project',name:'Renamed project',parent_id:'org'},partial:true});
    expect(cache.getQueryData(['node','project'])).toBeUndefined();
    off();cache.clear();
  });

  it('uses the same update path for another person’s live row and does not fetch on reconnect news', async () => {
    const cache = new QueryClient();
    cache.setQueryData(['provider', 'p1'], before);
    cache.setQueryData(['providers'], [before]);
    const reads = vi.spyOn(cache, 'invalidateQueries');
    await applyChanges(resourceChanges('provider', 'p1', { row: after }), cache);
    expect(cache.getQueryData(['provider', 'p1'])).toEqual(after);
    expect(cache.getQueryData(['providers'])).toEqual([after]);
    expect(reads).not.toHaveBeenCalled();
    cache.clear();
  });

  it('carries both JSON values to listeners without consuming the caller’s answer or issuing another request', async () => {
    const fetch = vi.fn(() => Promise.resolve(Response.json({ provider: after, job: null })));
    const client = createApiClient({ baseUrl: 'http://orch.test/api/v1', fetch });
    const listener = vi.fn<(act: Act) => void>();
    client.onAct(listener);
    const body = { name: after.name, expected_revision: 1 };
    const reply = await client.api.PATCH('/providers/{id}', { params: { path: { id: 'p1' } }, body });
    expect(listener).toHaveBeenCalledWith({ readerVersion: client.session.getState().readerVersion ?? 0, method: 'PATCH', path: '/providers/p1', input: body, answer: { provider: after, job: null } });
    expect(reply.data).toEqual({ provider: after, job: null });
    expect(fetch).toHaveBeenCalledTimes(1);
  });
});

describe('one key and no background refresh', () => {
  it('changes session reach without reloading personal preferences or unopened objects',async()=>{
    const cache=new LiveQueryClient();const preferences={sidebar:{folded:['p1']}};
    const readPreferences=vi.fn(()=>Promise.resolve(preferences));const readProvider=vi.fn(()=>Promise.resolve(after));
    cache.setQueryData(['me-state'],preferences);cache.setQueryData(['provider','p1'],before);cache.setQueryData(['provider','private'],before);
    const own=new QueryObserver(cache,{queryKey:['me-state'],queryFn:readPreferences,staleTime:Infinity});
    const shown=new QueryObserver(cache,{queryKey:['provider','p1'],queryFn:readProvider,staleTime:Infinity});
    const offOwn=own.subscribe(()=>undefined);const offShown=shown.subscribe(()=>undefined);
    const reset=vi.spyOn(cache,'resetQueries');
    await applyChanges([{session:true,mode:{as_admin:false,available:true}}],cache);
    expect(cache.getQueryData(['admin-mode'])).toEqual({as_admin:false,available:true});
    expect(readPreferences).not.toHaveBeenCalled();expect(readProvider).toHaveBeenCalledTimes(1);
    expect(cache.getQueryData(['provider','private'])).toBeUndefined();expect(reset).not.toHaveBeenCalled();
    offOwn();offShown();cache.clear();
  });

  it('repairs only one visible projection when a genuine empty answer cannot carry its result',async()=>{
    const cache=new LiveQueryClient();const first=vi.fn(()=>Promise.resolve(['new']));const second=vi.fn(()=>Promise.resolve(['unrelated']));
    cache.setQueryData(['channels','one'],[]);cache.setQueryData(['channels','two'],[]);
    const one=new QueryObserver(cache,{queryKey:['channels','one'],queryFn:first,staleTime:Infinity});
    const two=new QueryObserver(cache,{queryKey:['channels','two'],queryFn:second,staleTime:Infinity});
    const offOne=one.subscribe(()=>undefined);const offTwo=two.subscribe(()=>undefined);
    await applyChanges([{missing:[{key:['channels']}]}],cache);
    expect(first).toHaveBeenCalledTimes(1);expect(second).not.toHaveBeenCalled();
    offOne();offTwo();cache.clear();
  });

  it('shares job and setting identities across every reader', () => {
    expect(forkJob('j1').queryKey).toEqual(exportJob('j1').queryKey);
    expect(forkJob('j1').queryKey).toEqual(retentionJobQuery('j1').queryKey);
    expect(targetSettingsKey({ kind: 'provider', id: 'p1' })).toEqual(providerSettingsKey('p1'));
    expect(targetSettingsKey({ kind: 'environment', id: 'e1' })).toEqual(environmentSettingsKey('e1'));
    expect(queryClient.getDefaultOptions().queries?.refetchOnWindowFocus).toBe(false);
    expect(queryClient.getDefaultOptions().queries?.refetchOnReconnect).toBe(false);
  });

  it('does not let a legacy broad callback stale or refetch a list after an answer patched it', async () => {
    const cache = new LiveQueryClient();
    const read = vi.fn(() => Promise.resolve([before]));
    cache.setQueryData(['providers'], [before]);
    const observer = new QueryObserver(cache, { queryKey: ['providers'], queryFn: read, staleTime: Infinity });
    const off = observer.subscribe(() => undefined);
    applyRow(cache, { kind: 'provider', id: 'p1', value: after });
    await cache.invalidateQueries({ queryKey: ['providers'] });
    expect(cache.getQueryData(['providers'])).toEqual([after]);
    expect(cache.getQueryState(['providers'])?.isInvalidated).toBe(false);
    expect(read).not.toHaveBeenCalled();
    off(); cache.clear();
  });
  it('a model written with its companions leaves the settings read again, so that a second change in a row is made on the revisions now held', async () => {
    const cache = new QueryClient();
    const key = ['settings', 'thread-1'];
    const row = (name: string, revision: number | null) => ({ key: name, value: null, source: { scope: 'thread', node: null }, own: revision === null ? null : { value: null, locked: false, revision }, locked_by: null, writable: true, parts: [] });
    cache.setQueryData(key, [row('agent.model', null), row('agent.effort', null), row('agent.params', 1)]);
    const read = vi.fn(() => Promise.resolve([row('agent.model', 1), row('agent.effort', 1), row('agent.params', 2)]));
    const observer = new QueryObserver(cache, { queryKey: key, queryFn: read, staleTime: 60_000 });
    const off = observer.subscribe(() => undefined);
    try {
      const act = { method: 'PUT', path: '/nodes/thread-1/settings/agent.model', input: { value: 'gpt-b', expected_revision: 0, model_choice: { effort: { value: 'low', expected_revision: 0 }, params: { value: {}, expected_revision: 1 } } }, answer: row('agent.model', 1) } as unknown as Act;
      await applyChanges(findAct('PUT', '/nodes/thread-1/settings/agent.model', act)?.changes ?? [], cache);
      const held = cache.getQueryData<{ key: string; own: { revision: number } | null }[]>(key)!;
      expect(held.find((setting) => setting.key === 'agent.params')?.own?.revision).toBe(2);
      expect(held.find((setting) => setting.key === 'agent.effort')?.own?.revision).toBe(1);
      // A model written alone moves nothing beside it: the answer is all that is applied.
      read.mockClear();
      const alone = { ...act, input: { value: 'gpt-b', expected_revision: 1 } } as unknown as Act;
      await applyChanges(findAct('PUT', '/nodes/thread-1/settings/agent.model', alone)?.changes ?? [], cache);
      expect(read).not.toHaveBeenCalled();
    } finally { off(); cache.clear(); }
  });
  it('a row that says nothing new of a projection leaves it alone, so that a read of it under way is not retired', () => {
    const cache = new QueryClient();
    const key = ['thread-parameters', 'thread-1'];
    const row = { id: 'thread-1', kind: 'thread', name: 'Main', seq: 3, access: { permissions: ['thread.view'] } };
    const held = { thread: { ...row }, parameters: [{ key: 'service_tier', value: 'fast' }] };
    cache.setQueryData(key, held);
    const updated = cache.getQueryState(key)?.dataUpdateCount;
    applyThread(cache, { ...row } as unknown as Thread);
    expect(cache.getQueryState(key)?.dataUpdateCount).toBe(updated);
    expect(cache.getQueryData(key)).toBe(held);
    // A row that does say something new is written.
    applyThread(cache, { ...row, name: 'Renamed', seq: 4 } as unknown as Thread);
    expect(cache.getQueryData<typeof held>(key)!.thread.name).toBe('Renamed');
    cache.clear();
  });
});

describe('a place row does not rewrite a document directory that names the place', () => {
  it('keeps the kind of a directory reference when the place it names changes', () => {
    const cache = new QueryClient();
    const key = ['document', 'doc'];
    cache.setQueryData(key, { id: 'doc', title: 'Rollout plan', location: { parent: { kind: 'node_docs', id: 'place' }, basename: 'Rollout plan.md', ancestors: [] } });
    applyRow(cache, { kind: 'node', id: 'place', value: { id: 'place', kind: 'topic', name: 'Fix login' }, partial: true });
    expect(cache.getQueryData(key)).toMatchObject({ location: { parent: { kind: 'node_docs', id: 'place' } } });
    cache.clear();
  });
});

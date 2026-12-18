/** A new operator makes temporary work at an explicit place, keeps it or exports from the removal notice. */
import { expect, test } from '@playwright/test';
import type { BindingOptions, Place, PlaceHost } from '../../src/generated/api-types';
import { bodySent, ACME, scenario, signIn, arrived, mainArea } from './support.ts';
import { id, KIND } from '../doubles/fixtures.ts';
import { requestsOf, setDefaults } from './start-support.ts';

const DOUBLE=`http://127.0.0.1:${process.env.ORCH_DOUBLE_PORT ?? '31871'}`;
async function warning(environment:string):Promise<void> {
  const response=await fetch(`${DOUBLE}/__double/resources/temporary-warning`,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({id:environment})});
  if(!response.ok) throw new Error(`the warning was refused: ${response.status}`);
}
test.beforeEach(async()=>{await scenario();});

for(const width of [1440,400]) {
  test(`makes a temporary environment from its template in the viewed place and keeps it (${width}px)`,async({page})=>{
    await page.setViewportSize({width,height:900});await signIn(page);
    await page.goto(`/resources/templates/${id(KIND.template,1)}`);
    await page.getByRole('button',{name:'Add environment',exact:true}).click();
    const dialog=page.getByRole('dialog',{name:'Add environment'});
    await expect(dialog.getByRole('combobox',{name:'Belongs to'})).toHaveValue('Acme');
    await expect(dialog.getByRole('combobox',{name:'Template',exact:true})).toHaveValue('Default');
    await dialog.getByRole('textbox',{name:'Name',exact:true}).fill(`Disposable ${width}`);
    const temporary=dialog.getByRole('switch',{name:'Temporary',exact:true});
    await expect(temporary).toHaveAccessibleDescription('Delete this environment and its owned files after idle time. Existing directories are kept.');
    await temporary.click();
    await page.mouse.move(0,0);await temporary.hover();
    await expect(page.getByRole('tooltip')).toContainText('Deletes owned files after the idle limit, with advance warning. Choose Keep before the deadline to cancel deletion.');
    const created=page.waitForRequest(request=>request.method()==='POST'&&new URL(request.url()).pathname==='/api/v1/environments');
    await dialog.getByRole('button',{name:'Add environment',exact:true}).click();
    expect((await bodySent(await created))).toMatchObject({home_node_id:ACME.org,template_id:id(KIND.template,1),config:{'env.lifetime':'temporary'}});
    await expect(page.getByRole('heading',{name:`Disposable ${width}`,level:1})).toBeVisible();
    await expect(page.locator('[data-temporary-environment]:visible')).toContainText('Temporary; deletes');
    const kept=page.waitForResponse(response=>response.request().method()==='POST'&&new URL(response.url()).pathname.endsWith('/keep'));
    await page.locator('[data-temporary-environment]:visible').getByRole('button',{name:'Keep',exact:true}).click();
    expect((await kept).status()).toBe(200);
    await expect(page.locator('[data-temporary-environment]:visible')).toHaveCount(0);
    await page.reload();await expect(page.getByRole('heading',{name:`Disposable ${width}`,level:1})).toBeVisible();
    await expect(page.locator('[data-temporary-environment]:visible')).toHaveCount(0);
  });
}

test('the host entry presets that host and the owner can export directly from the warning notice',async({page})=>{
  await signIn(page);await page.goto(`/resources/hosts/${id(KIND.host,1)}`);
  await page.getByRole('button',{name:'Add environment',exact:true}).click();
  const dialog=page.getByRole('dialog',{name:'Add environment'});
  await expect(dialog.getByRole('combobox',{name:'Host',exact:true})).toHaveValue('host-1');
  await dialog.getByRole('textbox',{name:'Name',exact:true}).fill('Export experiment');
  await dialog.getByRole('switch',{name:'Temporary',exact:true}).click();
  const created=arrived(page.waitForResponse(response=>response.request().method()==='POST'&&new URL(response.url()).pathname==='/api/v1/environments'));
  await dialog.getByRole('button',{name:'Add environment',exact:true}).click();
  const reply:unknown=await (await created).json();
  expect(reply).toMatchObject({host:{id:id(KIND.host,1)}});
  await expect(page.getByRole('heading',{name:'Export experiment',level:1})).toBeVisible();
  const match=/\/resources\/environments\/([^/?]+)/.exec(page.url());
  if(match?.[1]===undefined) throw new Error('the environment did not open');
  await warning(match[1]);await page.goto('/inbox');
  const notice=page.locator('li[data-kind="environment.attention"]').filter({hasText:'Export experiment will be deleted'});
  await expect(notice).toContainText('owned files');
  await expect(notice.getByRole('button',{name:'Keep',exact:true})).toBeVisible();
  await notice.getByRole('button',{name:'Export files',exact:true}).click();
  const exportDialog=page.getByRole('dialog',{name:'Export workspace files'});
  const download=page.waitForEvent('download');
  await exportDialog.getByRole('button',{name:'Download ZIP',exact:true}).click();
  expect((await download).suggestedFilename()).toBe('Export experiment.zip');
  await exportDialog.getByRole('button',{name:'Close',exact:true}).last().click();
  await expect(page.locator('li[data-kind="job.finished"]').getByRole('button',{name:'Download ZIP',exact:true})).toBeVisible();
});

test('a refused place is focused with its error visible inside the creation window',async({page})=>{
  await page.setViewportSize({width:400,height:700});await signIn(page);await page.goto('/resources/environments');
  await page.getByRole('button',{name:'Add environment',exact:true}).click();
  await page.getByRole('menuitem',{name:/Make from a template/}).click();
  const dialog=page.getByRole('dialog',{name:'Add environment'});
  await expect(dialog.getByRole('combobox',{name:'Belongs to'})).toHaveValue('Acme');
  await page.route('**/api/v1/environments',async(route)=>{
    if(route.request().method()!=='POST'){await route.continue();return;}
    await route.fulfill({status:400,contentType:'application/problem+json',body:JSON.stringify({type:'orch:error:request.invalid',code:'request.invalid',title:'Choose a place',status:400,detail:'Choose a place',request_id:'place-refusal',errors:[{path:'home_node_id',message:'Choose a place you may create environments in.'}]})});
  });
  await dialog.getByRole('button',{name:'Add environment',exact:true}).click();
  const belongs=dialog.getByRole('combobox',{name:'Belongs to'});
  await expect(belongs).toBeFocused();await expect(belongs).toHaveAttribute('aria-invalid','true');
  await expect(belongs).toHaveAccessibleDescription('Choose a place you may create environments in.');
  await expect(dialog.getByText('Choose a place you may create environments in.')).toBeInViewport();
});

test('a new thread can choose disposable work without changing the topics lasting default',async({page})=>{
  await setDefaults(ACME.fixLogin,{'env.thread_default':'fresh'});
  let hosts: PlaceHost[] | null = null;
  await page.route(`**/nodes/${ACME.fixLogin}/binding/options**`, async (route) => {
    const response = await route.fetch();
    const offered = await response.json() as BindingOptions;
    if (hosts === null) {
      // The minimal binding fixture uses the same reader's native host judgements for New.
      const placements = await route.fetch({ url: new URL(`/api/v1/nodes/${ACME.fixLogin}/places`, route.request().url()).href });
      expect(placements.ok()).toBe(true);
      hosts = (await placements.json() as Place[]).filter((place): place is PlaceHost => !('environment' in place) && 'host' in place && place.usable);
      expect(hosts.length).toBeGreaterThan(0);
    }
    await route.fulfill({ response, json: { ...offered, hosts } });
  });
  await signIn(page);await page.goto(`/topic/${ACME.fixLogin}`);
  await mainArea(page).getByRole('tab',{name:/^Threads/}).click();
  await page.getByRole('tabpanel',{name:/^Threads/}).getByRole('button',{name:'New thread',exact:true}).click();
  const dialog=page.getByRole('dialog',{name:'New thread in Fix login'});
  // Where a thread runs is one compact field since 53a65218ab; its first row makes a new environment.
  await dialog.getByRole('combobox',{name:'Where it runs',exact:true}).click();
  await page.getByRole('option',{name:'New environment…',exact:true}).click();
  await dialog.getByRole('switch',{name:'Temporary',exact:true}).click();
  await dialog.getByRole('button',{name:'Create thread',exact:true}).click();
  await expect(page).toHaveURL(/\/thread\//);
  // The topic's guarded creation makes its new environment as part of the same request.
  const made=await requestsOf('POST',new RegExp(`/topics/${ACME.fixLogin}/threads$`));
  expect(made).toHaveLength(1);
  expect(made[0]?.body).toMatchObject({environment:{new:{config:{'env.lifetime':'thread'}}}});
  expect(await requestsOf('PUT',/\/default-environment$/)).toHaveLength(0);
});

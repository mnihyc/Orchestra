/** What starting a thread is asked from: the defaults each place gives the threads made in it, what a thread there could be bound to before it exists, and the acts that mend a default.
 *
 * The defaults are settings written at a place (an org, a project, a topic) and read from the nearest one down the
 * tree, as the real settings are; the team's way of working is written once at Web, so that every topic in it starts
 * from whole defaults, and a place of the tree that has none says so. What a thread could be bound to is the world's own
 * list of providers, profiles, models and environments, said for the person who asks and judged for one environment
 * (`Resources.bindingOptions`); this part only reads the settings that decide how. A control under `/__double/start`
 * writes or clears a default, and the lists the dialog and the inline starter choose among are asked at
 * `GET /nodes/{id}/binding/options`; what an existing thread could be bound to instead (the Switch dialog, the composer's
 * model and agent lists) at `GET /threads/{id}/binding/options`, from the defaults of the place it is in and judged for
 * the environment it runs in.
 */
import type { ArrangementType, BindingPool } from '../../src/generated/api-types.ts';
import type { BindingGround } from './resources.ts';
import { type Answer, type Part, type Person, Refusal, type World } from './world.ts';

const isText = (value: unknown): value is string => typeof value === 'string' && value !== '';
const asTypes = (value: unknown): ArrangementType[] | null => (Array.isArray(value) ? (value as ArrangementType[]) : null);

export class Starts implements Part {
  readonly world: World;
  /** What the fake was asked to change, in order, with the body: a page that sends a request through a stream cannot be asked what it sent, and the fake can. */
  private sent: { method: string; path: string; body: unknown }[] = [];
  /** Whether the request for what a thread could be bound to is served: a server that does not have it answers as for a request that is not there. */
  private served = true;
  /** The model pools the places offer, as the server lists them with each answer to what a thread could be bound to. */
  private pools: BindingPool[] = [];
  /** The pool each thread is bound to: its id and name as the thread's binding says them. */
  private bound = new Map<string, { id: string; name: string; policy: string | null }>();

  constructor(world: World) {
    this.world = world;
    this.reset();
  }

  reset(): void {
    this.sent = [];
    this.served = true;
    this.pools = [];
    this.bound = new Map();
  }

  /** The pool a thread is bound to, for its binding; none where it is bound to one model. */
  poolOf(thread: string): { id: string; name: string; policy: string | null } | undefined {
    return this.bound.get(thread);
  }

  /** A thread begins on a pool of those offered. */
  bindPool(thread: string, pool: string): void {
    const found = this.pools.find((entry) => entry.pool.id === pool);
    if (found !== undefined) this.bound.set(thread, { id: found.pool.id, name: found.pool.name, policy: found.policy?.type ?? null });
  }

  /** A model chosen for a thread binds it to that model: it lets go of the pool it had, as the server does for a model written to a thread. */
  letGo(thread: string): void {
    this.bound.delete(thread);
  }

  /** What the settings of a place say about how a thread made there is bound. */
  ground(nodeId: string, kind: 'topic' | 'project'): BindingGround {
    const settings = this.world.settings;
    const text = (key: string): string | null => {
      const value = settings.valueAt(nodeId, key).value;
      return isText(value) ? value : null;
    };
    const locked = (key: string) => settings.valueAt(nodeId, key).lockedBy !== null;
    return {
      node: { id: nodeId, kind },
      defaults: { provider: text('agent.default_provider_id'), agent: text('agent.default_agent_id'), model: text('agent.model'), effort: text('agent.effort'), locks: { provider: locked('agent.default_provider_id'), agent: locked('agent.default_agent_id'), model: locked('agent.model'), effort: locked('agent.effort') } },
      prefer: asTypes(settings.valueAt(nodeId, 'binding.prefer').value) ?? [],
      allowed: asTypes(settings.valueAt(nodeId, 'binding.allowed').value),
      environmentDefault: settings.valueAt(nodeId, 'env.thread_default').value === 'fresh' ? 'fresh' : 'shared',
      topicDefault: text('env.default_id'),
    };
  }

  /** The arrangement a thread made in a topic is bound with: the one named, if it can be had and is allowed, otherwise the first that can be had. */
  arrangementFor(topicId: string, agentId: string, providerId: string, environmentId: string | null, requested: ArrangementType | null): ArrangementType {
    const ground = this.ground(topicId, 'topic');
    return this.world.resources.settle(agentId, providerId, environmentId, requested, ground.prefer, ground.allowed);
  }

  handle(person: Person, method: string, path: string, query: URLSearchParams, body: Record<string, unknown>): Answer | null {
    const route = `${method} ${path}`;
    const places = this.world.places;
    let found: RegExpExecArray | null;
    // This part is asked first, so that it sees every request that changes something, whoever answers it.
    if (method !== 'GET') this.sent.push({ method, path, body });

    if ((found = /^GET \/nodes\/([^/]+)\/binding\/options$/.exec(route))) {
      const id = found[1] ?? '';
      const row = places.rowOf(id);
      if (!this.served) throw new Refusal(404, 'not_found', 'there is no such thing, or it was deleted');
      if (row === undefined || row.deleted || (row.kind !== 'topic' && row.kind !== 'project')) throw new Refusal(404, 'not_found', 'there is no such place, or it was deleted');
      places.need(person, id, row.kind === 'project' ? 'project.create_topics' : 'topic.start_threads');
      const fresh = query.get('environment_new') === 'true';
      if (fresh && query.has('environment_id')) throw new Refusal(400, 'request.invalid', 'choose one environment target');
      const ground = this.ground(id, row.kind);
      const answer = this.world.resources.bindingOptions(person, ground, query.get('environment_id'), fresh);
      // `provider_id` answers one provider; with `detail` of `choice` (or `access`) the arrangements of every agent but the one the defaults name are left out, as the server does.
      const only = query.get('provider_id');
      const detail = query.get('detail');
      if (detail !== null && detail !== 'full' && detail !== 'choice' && detail !== 'access') throw new Refusal(400, 'request.invalid', 'detail is full, choice or access');
      const providers = answer.providers.filter((entry) => only === null || entry.provider.id === only).map((entry) => detail === null || detail === 'full' ? entry
        : { ...entry, agents: entry.agents.map((agent) => entry.provider.id === ground.defaults.provider && agent.agent.id === ground.defaults.agent ? agent : { ...agent, arrangements: [] }) });
      return { status: 200, body: { ...answer, providers, pools: only === null ? this.pools : [] } };
    }

    if ((found = /^GET \/threads\/([^/]+)\/binding\/options$/.exec(route))) {
      // What an existing thread could be bound to instead: for whoever manages the thread, the lists of the place that
      // holds it, judged for the environment the thread runs in.
      const id = found[1] ?? '';
      const row = places.rowOf(id);
      if (!this.served) throw new Refusal(404, 'not_found', 'there is no such thing, or it was deleted');
      if (row === undefined || row.deleted || row.kind !== 'thread') throw new Refusal(404, 'not_found', 'there is no such thread, or it was deleted');
      places.need(person, id, 'thread.manage');
      let place = row.parent_id === null ? undefined : places.rowOf(row.parent_id);
      while (place !== undefined && place.kind !== 'topic' && place.kind !== 'project') place = place.parent_id === null ? undefined : places.rowOf(place.parent_id);
      if (place === undefined) throw new Refusal(404, 'not_found', 'there is no such place, or it was deleted');
      const environment = this.world.resources.bindingOf(id).environment;
      return { status: 200, body: { ...this.world.resources.bindingOptions(person, this.ground(place.id, place.kind === 'project' ? 'project' : 'topic'), environment === '' ? null : environment, false), pools: this.pools } };
    }

    if ((found = /^PUT \/topics\/([^/]+)\/default-environment$/.exec(route))) {
      const id = found[1] ?? '';
      if (places.rowOf(id)?.kind !== 'topic') return null;
      places.need(person, id, 'topic.manage');
      const chosen = typeof body.environment_id === 'string' ? body.environment_id : null;
      this.world.settings.handle(person, chosen === null ? 'DELETE' : 'PUT', `/nodes/${id}/settings/env.default_id`, new URLSearchParams(), { value: chosen });
      return { status: 200, body: places.topic(person, places.rowOf(id)!) };
    }
    return null;
  }

  control(path: string, body: Record<string, unknown>): Answer | null {
    if (path === '/sent') return { status: 200, body: this.sent };
    if (path === '/serve') {
      // Whether the request for what a thread could be bound to is answered at all.
      this.served = body.options !== false;
      return { status: 204 };
    }
    if (path === '/pools') {
      // The model pools the places offer: each as the server lists it, with the members that fit.
      this.pools = Array.isArray(body.pools) ? (body.pools as BindingPool[]) : [];
      return { status: 204 };
    }
    if (path === '/pool-thread') {
      // A thread that is bound to a pool already.
      if (typeof body.thread === 'string' && typeof body.pool === 'string') this.bindPool(body.thread, body.pool);
      return { status: 204 };
    }
    if (path === '/defaults') {
      // Writes the defaults of a place, or takes them away: `values` by key, with `null` for a key that is to be left unset.
      const node = typeof body.node === 'string' ? body.node : '';
      const values = typeof body.values === 'object' && body.values !== null ? (body.values as Record<string, unknown>) : {};
      for (const [key, value] of Object.entries(values)) {
        if (!this.world.settings.knows(key)) return { status: 400, body: { detail: `no setting ${key} here` } };
        if (value === null) this.world.settings.clearValue(node, key);
        else this.world.settings.setValue(node, key, value, body.locked === true);
      }
      return { status: 204 };
    }
    return null;
  }
}

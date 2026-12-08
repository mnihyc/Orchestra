/** API client for Shortcuts: the pointers to documents, chats, threads and places that a place keeps, and the moving
 * and removing of one wherever it is kept.
 *
 * A person's own shortcuts are what they starred: they are read and kept through `personal.ts` (`/me/favorites`),
 * and are moved and removed here like any other. A shortcut names its target as its reader may see it now; the
 * target is never touched by anything here.
 */
import { type InfiniteData, infiniteQueryOptions, type QueryClient } from '@tanstack/react-query';

import { api, done, ok } from '@/api/client';
import { favoritesKey } from '@/api/personal';
import type { PersonalTarget, Shortcut, ShortcutPage } from '@/generated/api-types';

export type { Shortcut } from '@/generated/api-types';

export const shortcutsKey = (nodeId: string) => ['shortcuts', nodeId] as const;

/** How many shortcuts of a place a page asks for. */
export const SHORTCUTS_PAGE = 100;

/** The shortcuts kept in a place, in the order they were put there. */
export const shortcutsOfPlaceQuery = (nodeId: string) =>
  infiniteQueryOptions({
    queryKey: shortcutsKey(nodeId),
    initialPageParam: null as string | null,
    queryFn: ({ pageParam, signal }) =>
      ok(
        api.GET('/nodes/{id}/shortcuts', {
          params: { path: { id: nodeId }, query: { limit: SHORTCUTS_PAGE, ...(pageParam === null ? {} : { cursor: pageParam }) } },
          signal,
        }),
      ),
    getNextPageParam: (page) => page.next_cursor,
  });

/**
 * The shortcuts to what the reader has just deleted read deleted at once, by the name it had, in every list of them held: a
 * place's and Starred. Those lists are read again after the deletion all the same; until they answer, the tree that knew it
 * first may already have let those rows go.
 */
export function sayDeleted(cache: QueryClient, targets: ReadonlySet<string>): void {
  const said = (items: readonly Shortcut[]): Shortcut[] | null => {
    const next = items.map((item): Shortcut => item.state === 'open' && targets.has(item.target.id)
      ? { ...item, state: 'deleted', last_name: item.last_name ?? item.item?.name ?? null }
      : item);
    return next.some((item, at) => item !== items[at]) ? next : null;
  };
  // Nothing is written where nothing changes: those lists are not shown anew.
  cache.setQueriesData<InfiniteData<ShortcutPage>>({ queryKey: ['shortcuts'] }, (data) => {
    if (data === undefined) return undefined;
    const pages = data.pages.map((page) => {
      const items = said(page.items);
      return items === null ? page : { ...page, items };
    });
    return pages.some((page, at) => page !== data.pages[at]) ? { ...data, pages } : undefined;
  });
  cache.setQueriesData<Shortcut[]>({ queryKey: favoritesKey, exact: true }, (data) => (data === undefined ? undefined : said(data) ?? undefined));
}

/** Whether a list of shortcuts held, a place's or Starred, has one that opens one of these targets. */
export function pointsToAny(cache: QueryClient, targets: ReadonlySet<string>): boolean {
  const opens = (items: readonly Shortcut[]) => items.some((item) => item.state === 'open' && targets.has(item.target.id));
  return cache.getQueriesData<InfiniteData<ShortcutPage>>({ queryKey: ['shortcuts'] }).some(([, data]) => data?.pages.some((page) => opens(page.items)) === true)
    || opens(cache.getQueryData<Shortcut[]>(favoritesKey) ?? []);
}

/** Keeps a shortcut in a place; the one kept there already answers. */
export function keepShortcut(nodeId: string, target: PersonalTarget): Promise<Shortcut> {
  return ok(api.POST('/nodes/{id}/shortcuts', { params: { path: { id: nodeId } }, body: target }));
}

/** Puts a shortcut in another place, or with `null` in the person's own list. */
export function moveShortcut(id: string, nodeId: string | null): Promise<Shortcut> {
  return ok(api.POST('/shortcuts/{id}/move', { params: { path: { id } }, body: { node_id: nodeId } }));
}

/** Removes a shortcut; its target is not touched. */
export function removeShortcut(id: string): Promise<void> {
  return done(api.DELETE('/shortcuts/{id}', { params: { path: { id } } }));
}

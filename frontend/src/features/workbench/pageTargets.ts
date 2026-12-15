/** Pure page locators for layout persistence and build tools; browser component loaders live in pages.ts. */
export const PAGE_ROUTES = [
  "/chat/$chatId/",
  "/place-chat/$nodeId/",
  "/",
  "/admin/$section/",
  "/admin/",
  "/approvals/",
  "/doc/$documentId/",
  "/document-folder/$folderId/",
  "/documents/$nodeId/",
  "/everything/",
  "/help/$article/",
  "/help/",
  "/inbox/",
  "/messages/$id/",
  "/inspect/$kind/$id/",
  "/org/$slug/",
  "/org/$slug/messages/",
  "/org/$slug/settings/$section/",
  "/project/$projectId/",
  "/project/$projectId/settings/",
  "/resources/agents/$id/",
  "/resources/agents/",
  "/resources/environments/$id/",
  "/resources/environments/",
  "/resources/hosts/$id/",
  "/resources/hosts/",
  "/resources/",
  "/resources/machines/$id/",
  "/resources/machines/",
  "/resources/mcp/$id/",
  "/resources/mcp/",
  "/resources/mounts/$id/",
  "/resources/mounts/",
  "/resources/pools/$id/",
  "/resources/pools/",
  "/resources/providers/$id/",
  "/resources/providers/",
  "/resources/skills/$id/",
  "/resources/skills/",
  "/resources/templates/$id/",
  "/resources/templates/",
  "/search/",
  "/settings/exports/",
  "/settings/imports/",
  "/settings/interface/",
  "/settings/notifications/",
  "/settings/profile/",
  "/settings/security/",
  "/settings/tokens/",
  "/settings/your-page/",
  "/settings/usage/",
  "/shared/",
  "/storage/",
  "/thread/$threadId/",
  "/topic/$topicId/",
  "/trace/$nodeId/",
  "/u/$username",
  "/usage/",
  "/workbench/",
] as const;

export type PageRoute = (typeof PAGE_ROUTES)[number];
export interface PageTarget {
  route: PageRoute;
  pathname: string;
  params: Record<string, string>;
  search: Record<string, unknown>;
  hash: string;
}
const ALIASES: Record<string, string> = { '/settings': '/settings/profile', '/settings/usage': '/usage', '/admin': '/admin/overview' };
/** The routes in the order they are tried, literal ones before parameterized ones, each with its pieces. They are made
 * once: a page is located for every tab and every link that is drawn, and sorting and splitting the whole list for
 * each of them showed in the first drawing of a page with many tabs open. */
const PATTERNS: readonly { route: PageRoute; pattern: readonly string[] }[] = [...PAGE_ROUTES]
  .sort((a, b) => a.split('$').length - b.split('$').length)
  .map((route) => ({ route, pattern: route.replace(/\/$/, '').split('/') }));

/** Match literal routes before parameterized routes; never accept external navigation or malformed segments. */
export function locatePage(pathname: string): Pick<PageTarget, 'route' | 'pathname' | 'params'> | null {
  const requested = pathname.replace(/\/$/, '') || '/';
  const path = ALIASES[requested] ?? requested;
  if (!path.startsWith('/') || path.startsWith('//') || path.includes('\\')) return null;
  if (path === '/') return { route: '/', pathname: '/', params: {} };
  const pieces = path.split('/');
  for (const { route, pattern } of PATTERNS) {
    if (pattern.length !== pieces.length) continue;
    const params: Record<string, string> = {};
    let matches = true;
    for (let at = 0; at < pattern.length; at += 1) {
      const part = pattern[at], piece = pieces[at];
      if (part === undefined || piece === undefined) { matches = false; break; }
      if (part.startsWith('$')) {
        try { params[part.slice(1)] = decodeURIComponent(piece); } catch { matches = false; break; }
        if (params[part.slice(1)] === '') { matches = false; break; }
      } else if (part !== piece) { matches = false; break; }
    }
    if (matches) return { route, pathname: path, params };
  }
  return null;
}

/** Parameters come only from a matching route pattern, with a local failure for malformed stored targets. */
export function pageParam(target: PageTarget, name: string): string {
  const value = target.params[name];
  if (value === undefined || value === '') throw new Error('This view has an invalid resource address.');
  return value;
}


/** A routed landing owns its sections and details; an identity below an unserved collection owns its own page. */
export function pageDestination(target: PageTarget): string {
  const parts = target.pathname.split('/').filter(Boolean);
  const root = '/' + (parts[0] ?? '');
  return locatePage(root) !== null || parts.length < 2 ? root : root + '/' + (parts[1] ?? '');
}

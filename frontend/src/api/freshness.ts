/** One policy for returning readers. Live answers revalidate on show; release data lives for the page. */
import type { QueryKey } from '@tanstack/react-query';

export const READ_NOW = { staleTime: 0 } as const;
export const RELEASE_READ = { staleTime: Infinity, gcTime: Infinity } as const;
/** Directory contents change less often than status; repeated searches should reuse the same letters. */
export const DEFAULT_READ_FRESHNESS_MS = { directory: 60_000, lookup: 15_000, report: 60_000, status: 5_000 };
type Window = keyof typeof DEFAULT_READ_FRESHNESS_MS;
type Policy = Window | 'release' | 'session' | 'shown';

export const READ_FRESHNESS: readonly { prefixes: readonly (readonly string[])[]; policy: Policy; bootstrap?: boolean }[] = [
  { prefixes: [['settings-registry'], ['harness-kinds'], ['drivers'], ['capabilities']], policy: 'release' },
  { prefixes: [['permissions'], ['notifiers']], policy: 'release', bootstrap: true },
  { prefixes: [['shell-bootstrap'], ['shell-check'], ['me'], ['me-state'], ['orgs'], ['admin-mode'], ['favorites'], ['chat-states'], ['notification-prefs'], ['away', 'summary']], policy: 'session', bootstrap: true },
  { prefixes: [['thread-shared-tree'], ['thread-shared'], ['tree-places'], ['document-links'], ['people'], ['org-groups'], ['recents']], policy: 'directory' },
  { prefixes: [['org'], ['node'], ['node-chat-opening'], ['settings'], ['admin', 'settings'], ['secrets'], ['host-settings'], ['environment-settings'], ['provider-settings']], policy: 'directory' },
  { prefixes: [['names'], ['search'], ['search-preview'], ['workspace-search'], ['start', 'directory'], ['holder-search'], ['people-search']], policy: 'lookup' },
  { prefixes: [['ports'], ['usage', 'health'], ['usage', 'limits'], ['usage', 'caps'], ['usage', 'mine'], ['usage', 'waiting'], ['provider-health']], policy: 'status' },
  { prefixes: [['meta']], policy: 'report', bootstrap: true },
  { prefixes: [['usage'], ['storage'], ['provider'], ['resource-library'], ['machine-programs']], policy: 'report' },
];
const policyFor = (key: QueryKey) => READ_FRESHNESS.find(({ prefixes }) => prefixes.some((prefix) => prefix.every((part, index) => key[index] === part)));
export const isBootstrapRead = (key: QueryKey): boolean => policyFor(key)?.bootstrap === true;

let settings: () => Record<string, unknown> = () => ({});
export function readFreshnessSettings(source: () => Record<string, unknown>): void { settings = source; }

/** How long an answer of one of the windows counts as current: the reader's own setting, or the default. */
export function freshnessOf(window: Window): number {
  const own = settings()[window];
  return typeof own === 'number' && Number.isSafeInteger(own) && own >= 0 ? own : DEFAULT_READ_FRESHNESS_MS[window];
}

export function readFreshness(key: QueryKey): number {
  const policy = policyFor(key)?.policy ?? 'shown';
  if (policy === 'release' || policy === 'session') return Infinity;
  if (policy === 'shown') return 0;
  return freshnessOf(policy);
}

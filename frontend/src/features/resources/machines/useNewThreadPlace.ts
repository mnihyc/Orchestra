/** The place a "New thread here" starts in, from a screen that has none: the topic or project the person was last in, where they may still start work. */
import { useQueries, useQuery } from '@tanstack/react-query';
import { useMemo } from 'react';

import { fetchTreePage, nodeQuery } from '@/api/nodes';
import type { Node, TreeNode } from '@/generated/api-types';
import { useOrgTree } from '@/realtime/stores/tree';
import { devicePlace } from '@/features/navigation/lastPlace';
import { type PlaceRef, placeOfNode } from '@/features/navigation/places';
import { canCreateIn, holds } from '@/lib/permissions';

/** How many of the newest places are asked whether a thread may be made in them. */
const TRIED = 5;

/** The places of a home that a thread may be made in, the newest first (identifiers are time-ordered): topics before projects. */
function newestCandidates(nodes: Iterable<TreeNode>): string[] {
  const live = [...nodes].filter((node) => !node.deleted && !node.archived);
  const newest = (kind: 'topic' | 'project') => live.filter((node) => node.kind === kind).map((node) => node.id).sort((one, other) => other.localeCompare(one));
  return [...newest('topic'), ...newest('project')].slice(0, TRIED);
}

/** Where "New thread here" starts: the place the person was last in, where they may still start work; failing that the newest topic
 * (else the newest project) of their home that they may make a thread in, from the tree the page holds or one read of it. */
export function useNewThreadPlace(enabled: boolean, homeId = ''): PlaceRef | null {
  const id = useMemo(() => (enabled ? devicePlace()?.node_id ?? null : null), [enabled]);
  const remembered = useQuery({ ...nodeQuery(id ?? ''), enabled: id !== null }).data;
  const usable = (node: Node | undefined): node is Node & { kind: 'topic' | 'project' } =>
    node !== undefined && (node.kind === 'topic' || node.kind === 'project') && !node.archived && canCreateIn(node.kind, node.access);
  const needsHome = enabled && homeId !== '' && !usable(remembered) && (id === null || remembered !== undefined);
  const held = useOrgTree(needsHome ? homeId : null).nodes;
  const read = useQuery({
    queryKey: ['new-thread-places', homeId],
    queryFn: async ({ signal }) => (await Promise.all((['topic', 'project'] as const).map((kind) => fetchTreePage(homeId, { kind, limit: 50 }, signal)))).flatMap((page) => page.nodes),
    enabled: needsHome && held.size === 0,
  });
  const ids = needsHome ? newestCandidates(held.size > 0 ? held.values() : read.data ?? []) : [];
  const tried = useQueries({ queries: ids.map((one) => nodeQuery(one)) });
  if (usable(remembered)) return placeOfNode(remembered);
  const found = tried.map((one) => one.data).find(usable);
  return found === undefined ? null : placeOfNode(found);
}

/** Where a first project is made, for a person with no place to start a thread in: the org that is their own home. */
export function useNewProjectPlace(enabled: boolean, homeId: string): PlaceRef | null {
  const node = useQuery({ ...nodeQuery(homeId), enabled: enabled && homeId !== '' }).data;
  if (node?.kind !== 'org' || node.archived || !holds(node.access, 'org.interact')) return null;
  return placeOfNode(node);
}
